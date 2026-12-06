use super::*;
use crate::{
    index::{IndexOptions, IndexStatus, cache::IndexCache, watch::WatchMode},
    worker::{WorkerOptions, WorkerSupervisor},
};
use std::sync::{Mutex, atomic::AtomicU64};
use tokio_util::sync::CancellationToken;

fn shared_with_cache(
    root: &std::path::Path,
    state_dir: &std::path::Path,
    cache: Option<IndexCache>,
) -> Arc<Shared> {
    let worker = Arc::new(
        WorkerSupervisor::new(
            std::env::current_exe().expect("test executable"),
            WorkerOptions::default(),
        )
        .expect("worker"),
    );
    Arc::new(Shared {
        root: root.canonicalize().expect("canonical root"),
        state_dir: state_dir.to_path_buf(),
        options: IndexOptions {
            watch_mode: WatchMode::Off,
            ..IndexOptions::default()
        },
        worker,
        cache: Mutex::new(cache),
        watcher: Mutex::new(None),
        status: Mutex::new(IndexStatus::default()),
        requested: AtomicU64::new(0),
        stopped: CancellationToken::new(),
    })
}

#[test]
fn normalize_paths_deduplicates_normalizes_separators_and_skips_empty_entries() {
    let input = vec![
        String::new(),
        ".".into(),
        "./".into(),
        "./src\\app.ts".into(),
        "src/app.ts".into(),
        ".\\docs\\notes.md".into(),
    ];
    let normalized = normalize_paths(&input);
    assert_eq!(
        normalized.into_iter().collect::<Vec<_>>(),
        vec!["docs/notes.md".to_owned(), "src/app.ts".to_owned()]
    );
}

#[tokio::test]
async fn sync_paths_returns_ok_for_empty_or_stopped_and_errors_without_open_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let state = dir.path().join("state");
    std::fs::create_dir_all(&root).expect("root");
    let shared = shared_with_cache(&root, &state, None);

    sync_paths(&shared, &[])
        .await
        .expect("empty paths short-circuits");
    sync_paths(&shared, &[".".into(), "./".into()])
        .await
        .expect("only empty-equivalent paths short-circuits");

    shared.stopped.cancel();
    sync_paths(&shared, &["notes.txt".into()])
        .await
        .expect("cancelled index short-circuits");

    let uncancelled = shared_with_cache(&root, &state, None);
    let stopped_handle = uncancelled.stopped.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        stopped_handle.cancel();
    });
    let err = sync_paths(&uncancelled, &["notes.txt".into()])
        .await
        .expect_err("closed cache returns unavailable when wait is cancelled");
    assert!(matches!(err, IndexError::Unavailable(_)));
}

#[tokio::test]
async fn sync_paths_updates_and_removes_admitted_paths_in_cache_and_status() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let state = dir.path().join("state");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::write(root.join(".gitignore"), "ignored.txt\n").expect("gitignore");
    std::fs::write(root.join("notes.txt"), "hello alpha\n").expect("notes");
    std::fs::write(root.join("ignored.txt"), "secret\n").expect("ignored");

    let mut cache = IndexCache::open(&state, "WAL").expect("open cache");
    cache
        .update(&crate::index::cache::IndexedFile {
            path: "ignored.txt".into(),
            language: None,
            size: 7,
            mtime_ms: 1,
            mode: 0,
            content_hash: "old".into(),
            junk: false,
            content: Some("secret\n".into()),
            symbols: Vec::new(),
            imports: Vec::new(),
            test_ranges: Vec::new(),
        })
        .expect("seed ignored row");
    let shared = shared_with_cache(&root, &state, Some(cache));

    sync_paths(
        &shared,
        &[
            "./notes.txt".into(),
            "notes.txt".into(),
            "ignored.txt".into(),
            "missing.txt".into(),
        ],
    )
    .await
    .expect("sync succeeds");

    let status = shared.status.lock().expect("status").clone();
    assert!(status.generation >= 3);
    assert_eq!(status.files, 1);

    let guard = shared.cache.lock().expect("cache");
    let cache = guard.as_ref().expect("open");
    assert!(cache.file("ignored.txt").expect("ignored lookup").is_none());
    assert!(cache.file("missing.txt").expect("missing lookup").is_none());
    let notes = cache
        .file("notes.txt")
        .expect("notes lookup")
        .expect("notes present");
    assert_eq!(notes.content.as_deref(), Some("hello alpha\n"));
    assert_eq!(cache.fts("alpha", 10).expect("fts").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_index_symbol_definitions_probes_exact_and_reports_truncation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let state = dir.path().join("state");
    std::fs::create_dir_all(&root).expect("root");
    let worker = Arc::new(
        WorkerSupervisor::new(
            std::env::current_exe().expect("test executable"),
            WorkerOptions::default(),
        )
        .expect("worker"),
    );
    let mut index = crate::index::WorkspaceIndex::start(
        root,
        state,
        worker,
        IndexOptions {
            watch_mode: WatchMode::Off,
            network_override: Some("0".into()),
            ..IndexOptions::default()
        },
    )
    .expect("start index");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = index.status();
            if status.generation >= 2 && !status.building && !status.refresh_pending {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("index opens and settles");

    {
        let mut guard = index.shared.cache.lock().expect("cache");
        let cache = guard.as_mut().expect("cache open");
        for (path, name) in [
            ("a.rs", "member"),
            ("b.rs", "Owner::member"),
            ("c.rs", "Other::member"),
            ("d.rs", "Member"),
        ] {
            cache
                .update(&crate::index::cache::IndexedFile {
                    path: path.into(),
                    language: Some("rust".into()),
                    size: 10,
                    mtime_ms: 1,
                    mode: 0o644,
                    content_hash: "h".into(),
                    junk: false,
                    content: None,
                    symbols: vec![crate::worker::WorkerSymbol {
                        name: name.into(),
                        kind: "function".into(),
                        start_line: 1,
                        start_col: 1,
                        end_line: 1,
                        detail: None,
                        doc: None,
                    }],
                    imports: Vec::new(),
                    test_ranges: Vec::new(),
                })
                .expect("update cache");
        }
    }

    let (rows, truncated) = index.symbol_definitions("member", 2).expect("bounded");
    assert!(truncated);
    assert_eq!(
        rows.iter()
            .map(|row| row.file.path.as_str())
            .collect::<Vec<_>>(),
        vec!["a.rs", "b.rs"]
    );

    let (rows, truncated) = index.symbol_definitions("member", 3).expect("exact limit");
    assert!(!truncated);
    assert_eq!(
        rows.iter()
            .map(|row| row.symbol.name.as_str())
            .collect::<Vec<_>>(),
        vec!["member", "Owner::member", "Other::member"]
    );

    let (rows, truncated) = index
        .symbol_definitions("Owner::member", 10)
        .expect("qualified");
    assert!(!truncated);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].file.path, "b.rs");

    {
        let _busy = index.shared.cache.lock().expect("hold cache");
        assert!(matches!(
            index.symbol_definitions("member", 10),
            Err(IndexError::Unavailable(_))
        ));
    }

    index.shutdown().await.expect("shutdown");
    assert!(matches!(
        index.symbol_definitions("member", 10),
        Err(IndexError::Unavailable(_))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_index_probes_report_truncation_at_exact_1000_ceiling() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let state = dir.path().join("state");
    std::fs::create_dir_all(&root).expect("root");
    let worker = Arc::new(
        WorkerSupervisor::new(
            std::env::current_exe().expect("test executable"),
            WorkerOptions::default(),
        )
        .expect("worker"),
    );
    let mut index = crate::index::WorkspaceIndex::start(
        root,
        state,
        worker,
        IndexOptions {
            watch_mode: WatchMode::Off,
            network_override: Some("0".into()),
            ..IndexOptions::default()
        },
    )
    .expect("start index");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = index.status();
            if status.generation >= 2 && !status.building && !status.refresh_pending {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("index opens and settles");

    {
        let mut guard = index.shared.cache.lock().expect("cache");
        let cache = guard.as_mut().expect("cache open");
        for i in 0..1005 {
            cache
                .update(&crate::index::cache::IndexedFile {
                    path: format!("f_{i:04}.rs"),
                    language: Some("rust".into()),
                    size: 16,
                    mtime_ms: 1,
                    mode: 0o644,
                    content_hash: "h".into(),
                    junk: false,
                    content: Some("fn needle() {}\n".into()),
                    symbols: vec![crate::worker::WorkerSymbol {
                        name: "needle".into(),
                        kind: "function".into(),
                        start_line: 1,
                        start_col: 1,
                        end_line: 1,
                        detail: None,
                        doc: None,
                    }],
                    imports: Vec::new(),
                    test_ranges: Vec::new(),
                })
                .expect("update cache");
        }
    }

    let (defs, defs_truncated) = index.symbol_definitions("needle", 1000).expect("defs 1000");
    assert!(defs_truncated);
    assert_eq!(defs.len(), 1000);

    let (paths, fts_truncated) = index.fts_paths("needle", 1000).expect("fts 1000");
    assert!(fts_truncated);
    assert_eq!(paths.len(), 1000);

    let (zero_defs, zero_defs_truncated) = index.symbol_definitions("needle", 0).expect("defs 0");
    assert!(!zero_defs_truncated);
    assert!(zero_defs.is_empty());

    let (zero_paths, zero_fts_truncated) = index.fts_paths("needle", 0).expect("fts 0");
    assert!(!zero_fts_truncated);
    assert!(zero_paths.is_empty());

    index.shutdown().await.expect("shutdown");
}
