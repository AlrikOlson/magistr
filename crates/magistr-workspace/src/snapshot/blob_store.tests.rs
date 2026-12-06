use super::*;
use std::fs;
use std::time::{Duration, UNIX_EPOCH};

fn blob_file(root: &Path, digest: &str) -> PathBuf {
    root.join(".magistr/workspace/source-snapshots/blobs")
        .join(format!("{digest}.zst"))
}

fn set_mtime(path: &Path, secs: u64) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn put_get_has_round_trip_and_deduplicates() {
    let root = tempfile::tempdir().unwrap();
    let store = SnapshotBlobStore::open(root.path());
    let payload = b"pub fn retained() -> i32 { 42 }\n";
    let digest = sha256_hex(payload);

    assert!(!store.has(&digest));
    assert_eq!(store.get(&digest).unwrap(), None);

    store.put(&digest, payload).unwrap();
    assert!(store.has(&digest));
    assert_eq!(store.get(&digest).unwrap(), Some(payload.to_vec()));

    let stored_path = blob_file(root.path(), &digest);
    assert!(stored_path.is_file());
    let modified_before = fs::metadata(&stored_path).unwrap().modified().unwrap();
    store.put(&digest, payload).unwrap();
    let modified_after = fs::metadata(&stored_path).unwrap().modified().unwrap();
    assert_eq!(modified_before, modified_after);

    let empty_digest = sha256_hex(b"");
    store.put(&empty_digest, b"").unwrap();
    assert_eq!(store.get(&empty_digest).unwrap(), Some(Vec::new()));
}

#[test]
fn put_and_get_reject_invalid_digests_and_mismatched_bytes() {
    let root = tempfile::tempdir().unwrap();
    let store = SnapshotBlobStore::open(root.path());

    for bad in ["", "short", "../escape", &"A".repeat(64), &"z".repeat(64)] {
        assert!(!store.has(bad));
        assert!(matches!(
            store.put(bad, b"hello"),
            Err(SnapshotError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.get(bad),
            Err(SnapshotError::InvalidInput { .. })
        ));
    }

    let wrong_digest = sha256_hex(b"expected bytes");
    assert!(matches!(
        store.put(&wrong_digest, b"different bytes"),
        Err(SnapshotError::InvalidInput { .. })
    ));
    assert!(!store.has(&wrong_digest));
}

#[test]
fn put_skips_oversized_files_without_error() {
    let root = tempfile::tempdir().unwrap();
    let store = SnapshotBlobStore::open(root.path());
    let oversized = vec![b'x'; SnapshotBlobStore::MAX_FILE_BYTES + 1];
    let digest = sha256_hex(&oversized);

    store.put(&digest, &oversized).unwrap();
    assert!(!store.has(&digest));
    assert_eq!(store.get(&digest).unwrap(), None);
}

#[test]
fn get_rejects_corrupt_zstd_mismatched_digest_and_oversized_decompression() {
    let root = tempfile::tempdir().unwrap();
    let store = SnapshotBlobStore::open(root.path());
    let payload = b"valid original content";
    let digest = sha256_hex(payload);
    store.put(&digest, payload).unwrap();
    let path = blob_file(root.path(), &digest);

    fs::write(&path, b"not zstd").unwrap();
    assert!(matches!(store.get(&digest), Err(SnapshotError::Io { .. })));

    let wrong_compressed = zstd::stream::encode_all(&b"tampered"[..], 0).unwrap();
    fs::write(&path, wrong_compressed).unwrap();
    assert!(matches!(
        store.get(&digest),
        Err(SnapshotError::Io { detail, .. }) if detail.contains("SHA-256")
    ));

    let bomb = vec![b'a'; SnapshotBlobStore::MAX_FILE_BYTES + 1];
    let bomb_compressed = zstd::stream::encode_all(bomb.as_slice(), 0).unwrap();
    fs::write(&path, bomb_compressed).unwrap();
    assert!(matches!(
        store.get(&digest),
        Err(SnapshotError::Io { detail, .. }) if detail.contains("exceeds 1 MiB")
    ));

    // Valid zstd frame advertising a 2 GiB window with an empty final raw block.
    let window_bomb = [0x28_u8, 0xb5, 0x2f, 0xfd, 0x00, 0xa8, 0x01, 0x00, 0x00];
    fs::write(&path, window_bomb).unwrap();
    assert!(matches!(store.get(&digest), Err(SnapshotError::Io { .. })));
}

#[test]
fn put_prunes_oldest_blobs_by_modified_time_down_to_max_bytes() {
    let root = tempfile::tempdir().unwrap();
    let make_payload = |seed: u8| -> Vec<u8> {
        (0..256_u32)
            .map(|i| ((i.wrapping_mul(31).wrapping_add(seed as u32 * 17)) & 0xff) as u8)
            .collect()
    };
    let p1 = make_payload(1);
    let p2 = make_payload(2);
    let p3 = make_payload(3);
    let d1 = sha256_hex(&p1);
    let d2 = sha256_hex(&p2);
    let d3 = sha256_hex(&p3);

    let seed_store = SnapshotBlobStore::open(root.path());
    seed_store.put(&d1, &p1).unwrap();
    seed_store.put(&d2, &p2).unwrap();
    let size1 = fs::metadata(blob_file(root.path(), &d1)).unwrap().len();
    let size2 = fs::metadata(blob_file(root.path(), &d2)).unwrap().len();

    set_mtime(&blob_file(root.path(), &d1), 10);
    set_mtime(&blob_file(root.path(), &d2), 20);

    // Put p3 under a cap that fits two compressed blobs (~size1 + size2) but not all three.
    let bounded = SnapshotBlobStore::open(root.path()).with_max_bytes(size1 + size2);
    bounded.put(&d3, &p3).unwrap();

    assert!(!bounded.has(&d1), "oldest blob should be evicted");
    assert!(bounded.has(&d2), "newer existing blob should be retained");
    assert!(bounded.has(&d3), "just-written blob must be retained");
    assert_eq!(bounded.get(&d1).unwrap(), None);
    assert_eq!(bounded.get(&d2).unwrap(), Some(p2));
    assert_eq!(bounded.get(&d3).unwrap(), Some(p3.clone()));

    // Zero-byte cap still keeps the just-written blob and evicts older ones.
    let p4 = make_payload(4);
    let d4 = sha256_hex(&p4);
    let zero_cap = SnapshotBlobStore::open(root.path()).with_max_bytes(0);
    zero_cap.put(&d4, &p4).unwrap();
    assert!(!zero_cap.has(&d2));
    assert!(!zero_cap.has(&d3));
    assert!(zero_cap.has(&d4));
    assert_eq!(zero_cap.get(&d4).unwrap(), Some(p4));
}
