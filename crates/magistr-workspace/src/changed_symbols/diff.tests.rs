use std::collections::HashMap;
use std::fs;

use super::*;
use crate::changed_symbols::extract::extract_symbols;
use crate::snapshot::{ChangeKind, SelectionPolicy, SourceSnapshot};

fn assert_sig_and_body_split(
    lang: &str,
    base: &str,
    body_edit: &str,
    sig_edit: &str,
    target: &str,
) {
    let body_diff = diff_file_symbols(lang, Some(base), Some(body_edit)).expect("body diff");
    let FileSymbolDetail::Symbols { changed, .. } = body_diff else {
        panic!("expected symbol diff for {lang}");
    };
    let hit = changed
        .iter()
        .find(|item| item.name == target)
        .unwrap_or_else(|| panic!("{lang}: missing {target} in {changed:?}"));
    assert_eq!(hit.change, SymbolChangeKind::BodyChanged, "{lang}: {hit:?}");

    let sig_diff = diff_file_symbols(lang, Some(base), Some(sig_edit)).expect("sig diff");
    let FileSymbolDetail::Symbols { changed, .. } = sig_diff else {
        panic!("expected symbol diff for {lang}");
    };
    let hit = changed
        .iter()
        .find(|item| item.name == target)
        .unwrap_or_else(|| panic!("{lang}: missing {target} in {changed:?}"));
    assert_eq!(
        hit.change,
        SymbolChangeKind::SignatureChanged,
        "{lang}: {hit:?}"
    );
}

#[test]
fn symbol_language_covers_twelve_grammars_and_excludes_json() {
    for path in [
        "a.rs", "a.ts", "a.tsx", "a.js", "a.py", "a.go", "a.java", "a.c", "a.cpp", "a.cs", "a.rb",
        "a.sh",
    ] {
        assert!(
            symbol_language(path).is_some(),
            "{path} should be supported"
        );
    }
    assert_eq!(symbol_language("config.json"), None);
    assert_eq!(symbol_language("README.md"), None);
}

#[test]
fn symbol_change_kind_helpers_match_specification() {
    assert!(SymbolChangeKind::Added.signature_changed());
    assert!(SymbolChangeKind::Added.body_changed());
    assert!(SymbolChangeKind::Removed.signature_changed());
    assert!(SymbolChangeKind::Removed.body_changed());
    assert!(SymbolChangeKind::SignatureChanged.signature_changed());
    assert!(!SymbolChangeKind::SignatureChanged.body_changed());
    assert!(!SymbolChangeKind::BodyChanged.signature_changed());
    assert!(SymbolChangeKind::BodyChanged.body_changed());
    assert!(SymbolChangeKind::SignatureAndBodyChanged.signature_changed());
    assert!(SymbolChangeKind::SignatureAndBodyChanged.body_changed());
}

#[test]
fn rust_symbols_handle_impls_traits_non_body_items_and_line_shifts() {
    let before = "\
struct Point { x: i32 }
enum Color { Red }
const LIMIT: usize = 10;
type Alias = i32;
macro_rules! m { () => { 1 }; }
trait Draw {
    fn draw(&self);
    fn tag(&self) -> &str { \"a\" }
}
impl Point {
    fn norm(&self) -> i32 { self.x }
}
impl Draw for Point {
    fn draw(&self) { let _ = self.x; }
}
fn stay(v: i32) -> i32 { v }
";
    let after = "\
// shifted down
struct Point { x: i64 }
enum Color { Red, Blue }
const LIMIT: usize = 20;
type Alias = i64;
macro_rules! m { () => { 2 }; }
trait Draw {
    fn draw(&self, scale: i32);
    fn tag(&self) -> &str { \"b\" }
}
impl Point {
    fn norm(&self) -> i64 { self.x as i64 }
}
impl Draw for Point {
    fn draw(&self) { let _ = self.x + 1; }
}
fn stay(v: i32) -> i32 { v }
fn added_fn() {}
";
    let detail = diff_file_symbols("rust", Some(before), Some(after)).expect("rust diff");
    let FileSymbolDetail::Symbols {
        language,
        added,
        removed,
        changed,
    } = detail
    else {
        panic!("expected symbol detail");
    };
    assert_eq!(language, "rust");
    assert!(removed.is_empty());
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].name, "added_fn");
    assert_eq!(added[0].change, SymbolChangeKind::Added);
    assert!(!changed.iter().any(|c| c.name == "stay"));

    let by_name: HashMap<_, _> = changed
        .iter()
        .map(|c| ((c.name.as_str(), c.detail.as_deref()), c))
        .collect();
    assert_eq!(
        by_name[&("Point", None)].change,
        SymbolChangeKind::SignatureChanged
    );
    assert_eq!(
        by_name[&("Color", None)].change,
        SymbolChangeKind::SignatureChanged
    );
    assert_eq!(
        by_name[&("LIMIT", None)].change,
        SymbolChangeKind::SignatureChanged
    );
    assert_eq!(
        by_name[&("Alias", None)].change,
        SymbolChangeKind::SignatureChanged
    );
    assert_eq!(
        by_name[&("m", None)].change,
        SymbolChangeKind::SignatureChanged
    );
    assert_eq!(
        by_name[&("Draw::draw", None)].change,
        SymbolChangeKind::SignatureChanged
    );
    assert_eq!(
        by_name[&("Draw::tag", None)].change,
        SymbolChangeKind::BodyChanged
    );
    assert_eq!(
        by_name[&("Point::norm", None)].change,
        SymbolChangeKind::SignatureAndBodyChanged
    );
    let impl_draw = by_name[&("Point::draw", Some("Draw"))];
    assert_eq!(impl_draw.change, SymbolChangeKind::BodyChanged);
    assert_eq!(impl_draw.before_lines, Some((14, 14)));
    assert_eq!(impl_draw.after_lines, Some((15, 15)));
}

#[test]
fn rust_trait_impl_details_do_not_collide_for_same_method_name() {
    let before = "\
trait Alpha { fn run(&self); }
trait Beta { fn run(&self); }
struct Job;
impl Alpha for Job { fn run(&self) { let _ = 1; } }
impl Beta for Job { fn run(&self) { let _ = 2; } }
";
    let after = "\
trait Alpha { fn run(&self); }
trait Beta { fn run(&self); }
struct Job;
impl Alpha for Job { fn run(&self) { let _ = 1; } }
impl Beta for Job { fn run(&self) { let _ = 3; } }
";
    let FileSymbolDetail::Symbols { changed, .. } =
        diff_file_symbols("rust", Some(before), Some(after)).expect("diff")
    else {
        panic!("expected symbols");
    };
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].name, "Job::run");
    assert_eq!(changed[0].detail.as_deref(), Some("Beta"));
    assert_eq!(changed[0].change, SymbolChangeKind::BodyChanged);
}

#[test]
fn typescript_tsx_and_javascript_extract_arrows_methods_and_types() {
    assert_sig_and_body_split(
        "typescript",
        "export const add = (a: number): number => { return a + 1; };",
        "export const add = (a: number): number => { return a + 2; };",
        "export const add = (a: number, b: number): number => { return a + 1; };",
        "add",
    );
    assert_sig_and_body_split(
        "javascript",
        "const fnExpr = function(x) { return x; };",
        "const fnExpr = function(x) { return x + 1; };",
        "const fnExpr = function(x, y) { return x; };",
        "fnExpr",
    );
    assert_sig_and_body_split(
        "tsx",
        "export function Card(props: { n: number }) { return <div>{props.n}</div>; }",
        "export function Card(props: { n: number }) { return <span>{props.n}</span>; }",
        "export function Card(props: { n: string }) { return <div>{props.n}</div>; }",
        "Card",
    );

    let iface_diff = diff_file_symbols(
        "typescript",
        Some("interface Shape { area(): number; }\ntype Id = string;\nenum Kind { A }\n"),
        Some("interface Shape { area(): string; }\ntype Id = number;\nenum Kind { A, B }\n"),
    )
    .expect("ts non-body types");
    let FileSymbolDetail::Symbols { changed, .. } = iface_diff else {
        panic!("expected symbols");
    };
    assert_eq!(changed.len(), 3);
    assert!(
        changed
            .iter()
            .all(|item| item.change == SymbolChangeKind::SignatureChanged)
    );
}

#[test]
fn python_go_and_bash_split_signatures_and_bodies() {
    assert_sig_and_body_split(
        "python",
        "def compute(x: int) -> int:\n    return x + 1\n",
        "def compute(x: int) -> int:\n    return x + 2\n",
        "def compute(x: int, y: int) -> int:\n    return x + 1\n",
        "compute",
    );
    assert_sig_and_body_split(
        "go",
        "package p\nfunc (s *Svc) Run(n int) int { return n }\n",
        "package p\nfunc (s *Svc) Run(n int) int { return n + 1 }\n",
        "package p\nfunc (s *Svc) Run(n int64) int { return n }\n",
        "Run",
    );
    assert_sig_and_body_split(
        "bash",
        "greet() {\n  echo hi\n}\n",
        "greet() {\n  echo bye\n}\n",
        "function greet() {\n  echo hi\n}\n",
        "greet",
    );
}

#[test]
fn c_cpp_java_and_csharp_handle_classes_overloads_and_members() {
    assert_sig_and_body_split(
        "c",
        "int *lookup(int k) { return 0; }\n",
        "int *lookup(int k) { return &k; }\n",
        "long *lookup(int k) { return 0; }\n",
        "lookup",
    );
    assert_sig_and_body_split(
        "cpp",
        "class Box { public: int get(); };\nint Box::get() { return 1; }\n",
        "class Box { public: int get(); };\nint Box::get() { return 2; }\n",
        "class Box { public: int get(); };\nlong Box::get() { return 1; }\n",
        "Box::get",
    );
    assert_sig_and_body_split(
        "csharp",
        "public class Runner { public int Run(int x) { return x; } }\n",
        "public class Runner { public int Run(int x) { return x + 1; } }\n",
        "public class Runner { public int Run(long x) { return x; } }\n",
        "Run",
    );
    assert_sig_and_body_split(
        "csharp",
        "public class Runner { public int Expr(int x) => x; }\n",
        "public class Runner { public int Expr(int x) => x + 1; }\n",
        "public class Runner { public int Expr(long x) => x; }\n",
        "Expr",
    );

    // Java overloaded methods matched in declaration order without collision
    let java_before = "\
class App {
  void log(int x) { System.out.println(x); }
  void log(String s) { System.out.println(s); }
}
";
    let java_after = "\
class App {
  void log(int x) { System.out.println(x); }
  void log(String s) { System.out.println(s + \"!\"); }
}
";
    let FileSymbolDetail::Symbols { changed, .. } =
        diff_file_symbols("java", Some(java_before), Some(java_after)).expect("java diff")
    else {
        panic!("expected symbols");
    };
    let log_hits: Vec<_> = changed.iter().filter(|c| c.name == "log").collect();
    assert_eq!(log_hits.len(), 1);
    assert_eq!(log_hits[0].change, SymbolChangeKind::BodyChanged);
    assert_eq!(log_hits[0].before_lines, Some((3, 3)));
}

#[test]
fn ruby_methods_classes_and_empty_bodies_diff_accurately() {
    assert_sig_and_body_split(
        "ruby",
        "module Api\n  class Client\n    def fetch(id)\n      id\n    end\n  end\nend\n",
        "module Api\n  class Client\n    def fetch(id)\n      id + 1\n    end\n  end\nend\n",
        "module Api\n  class Client\n    def fetch(id, strict)\n      id\n    end\n  end\nend\n",
        "fetch",
    );

    let empty_to_body = diff_file_symbols(
        "ruby",
        Some("def ping(a)\nend\n"),
        Some("def ping(a)\n  a\nend\n"),
    )
    .expect("ruby empty body diff");
    let FileSymbolDetail::Symbols { changed, .. } = empty_to_body else {
        panic!("expected symbols");
    };
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].change, SymbolChangeKind::BodyChanged);
}

#[test]
fn broken_source_recovers_intact_symbols_and_unknown_lang_returns_none() {
    assert!(extract_symbols("cobol", "DISPLAY 'HI'.").is_none());
    let detail = diff_file_symbols(
        "rust",
        Some("fn ok() -> i32 { 1 }\nfn broken( {\n"),
        Some("fn ok() -> i32 { 2 }\nfn broken( {\n"),
    )
    .expect("recovery");
    let FileSymbolDetail::Symbols { changed, .. } = detail else {
        panic!("expected symbols");
    };
    assert_eq!(changed[0].name, "ok");
    assert_eq!(changed[0].change, SymbolChangeKind::BodyChanged);
}

#[test]
fn diff_snapshots_reports_symbols_and_all_file_level_reasons_and_serde() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join(".git")).expect("git");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(
        root.join("src/a.rs"),
        "fn keep() {}\nfn edit() -> i32 { 1 }\n",
    )
    .expect("a.rs");
    fs::write(root.join("src/del.rs"), "fn gone() {}\n").expect("del.rs");
    fs::write(root.join("config.json"), "{\"a\":1}\n").expect("json");
    fs::write(root.join("blob.bin"), b"\x00\x01\x02").expect("bin");
    fs::write(root.join("unretained.rs"), "fn old() {}\n").expect("unretained");

    let before = SourceSnapshot::capture(root, SelectionPolicy::default()).expect("before");

    // Do NOT retain before content yet: simulate unretained missing earlier content,
    // except let's verify unretained.rs gets MissingEarlierContent when modified.
    fs::write(
        root.join("src/a.rs"),
        "// moved\nfn keep() {}\nfn edit() -> i32 { 2 }\n",
    )
    .expect("a.rs after");
    fs::remove_file(root.join("src/del.rs")).expect("rm del.rs");
    fs::write(root.join("src/new.rs"), "fn created() {}\n").expect("new.rs");
    fs::write(root.join("config.json"), "{\"a\":2}\n").expect("json after");
    fs::write(root.join("blob.bin"), b"\x00\x01\x03").expect("bin after");
    fs::write(root.join("unretained.rs"), "fn now() {}\n").expect("unretained after");

    let after = SourceSnapshot::capture(root, SelectionPolicy::default()).expect("after");
    // Modify new.rs on disk after `after` capture without retaining `after` -> MissingLaterContent.
    fs::write(root.join("src/new.rs"), "fn mutated_later() {}\n").expect("drift new.rs");

    let mut known_blobs = HashMap::from([(
        before.manifest.entries["src/a.rs"].digest.clone(),
        FileContent::Text("fn keep() {}\nfn edit() -> i32 { 1 }\n".to_owned()),
    )]);
    let report = diff_snapshots(root, &before, &after, &mut |digest| {
        known_blobs.remove(digest)
    });
    assert_eq!(report.before_revision, before.revision());
    assert_eq!(report.after_revision, after.revision());

    let by_path: HashMap<_, _> = report.files.iter().map(|f| (f.path.as_str(), f)).collect();
    assert_eq!(by_path["src/a.rs"].kind, ChangeKind::Modified);
    assert!(matches!(
        &by_path["src/a.rs"].detail,
        FileSymbolDetail::Symbols { changed, .. }
            if changed.len() == 1 && changed[0].name == "edit" && changed[0].change == SymbolChangeKind::BodyChanged
    ));
    assert!(matches!(
        &by_path["config.json"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::UnsupportedLanguage,
            ..
        }
    ));
    assert!(matches!(
        &by_path["blob.bin"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::NonText,
            ..
        }
    ));
    assert!(matches!(
        &by_path["src/del.rs"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingEarlierContent,
            ..
        }
    ));
    assert!(matches!(
        &by_path["unretained.rs"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingEarlierContent,
            ..
        }
    ));
    assert!(matches!(
        &by_path["src/new.rs"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingLaterContent,
            ..
        }
    ));

    let json = serde_json::to_string(&report).expect("serialize");
    let decoded: ChangedSymbolsReport = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, report);
}

#[test]
fn diff_snapshots_handles_explicit_missing_to_present_and_live_disk_fallback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join(".git")).expect("git");
    let policy = SelectionPolicy::default().with_artifact("src/late.rs");
    let before = SourceSnapshot::capture(root, policy.clone()).expect("before");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(root.join("src/late.rs"), "pub fn appear() {}\n").expect("late");
    let after = SourceSnapshot::capture(root, policy).expect("after");

    let report = diff_snapshots(root, &before, &after, &mut |_| None);
    assert_eq!(report.files.len(), 1);
    let file = &report.files[0];
    assert_eq!(file.path, "src/late.rs");
    assert_eq!(file.kind, ChangeKind::Modified);
    assert_eq!(file.before_hash, None);
    assert!(file.after_hash.is_some());
    assert!(matches!(
        &file.detail,
        FileSymbolDetail::Symbols { added, removed, changed, .. }
            if added.len() == 1 && added[0].name == "appear" && removed.is_empty() && changed.is_empty()
    ));
}

#[test]
fn remaining_constructs_across_languages_and_invalid_utf8_report_accurately() {
    assert_sig_and_body_split(
        "python",
        "def f(x):\n    return x\n",
        "def f(x):\n    # added comment\n    return x + 1\n",
        "def f(x, y):\n    return x\n",
        "f",
    );
    assert_sig_and_body_split(
        "ruby",
        "class Bag\n  def self.build(n)\n    n\n  end\nend\n",
        "class Bag\n  def self.build(n)\n    n * 2\n  end\nend\n",
        "class Bag\n  def self.build(n, m)\n    n\n  end\nend\n",
        "build",
    );
    assert_sig_and_body_split(
        "java",
        "public record Pair(int a, int b) { public int sum() { return a + b; } }\n",
        "public record Pair(int a, int b) { public int sum() { return a + b + 1; } }\n",
        "public record Pair(long a, int b) { public int sum() { return a + b; } }\n",
        "Pair",
    );
    assert_sig_and_body_split(
        "rust",
        "mod inner { pub fn work() -> i32 { 1 } }\n",
        "mod inner { pub fn work() -> i32 { 2 } }\n",
        "pub mod inner { pub fn work() -> i32 { 1 } }\n",
        "inner",
    );
    assert_sig_and_body_split(
        "typescript",
        "export abstract class Base { abstract id(): string; run() { return 1; } }\n",
        "export abstract class Base { abstract id(): string; run() { return 2; } }\n",
        "export abstract class Base { abstract id(): string; run(n: number) { return 1; } }\n",
        "run",
    );

    let go_type = diff_file_symbols(
        "go",
        Some("package p\ntype Point struct { X int }\n"),
        Some("package p\ntype Point struct { X int; Y int }\n"),
    )
    .expect("go type_spec");
    assert!(matches!(
        go_type,
        FileSymbolDetail::Symbols { changed, .. }
            if changed.len() == 1 && changed[0].name == "Point" && changed[0].change == SymbolChangeKind::SignatureChanged
    ));

    let c_fwd = diff_file_symbols(
        "c",
        Some("struct point make_origin(void);\nstruct point { int x; };\n"),
        Some("struct point make_origin(void);\nstruct point { int x; int y; };\n"),
    )
    .expect("c struct");
    assert!(matches!(
        c_fwd,
        FileSymbolDetail::Symbols { changed, .. }
            if changed.len() == 1 && changed[0].name == "point" && changed[0].change == SymbolChangeKind::SignatureChanged
    ));

    // Invalid UTF-8 without NUL bytes is classified EntryKind::Text by capture,
    // yet must surface as FileLevelReason::NonText rather than Missing*Content.
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join(".git")).expect("git");
    fs::write(root.join("bad.rs"), b"fn a() {}\n").expect("bad before");
    let before = SourceSnapshot::capture(root, SelectionPolicy::default()).expect("before");
    fs::write(root.join("bad.rs"), b"fn a() {} // \xff\xfe\n").expect("bad after");
    let after = SourceSnapshot::capture(root, SelectionPolicy::default()).expect("after");

    let mut blobs = HashMap::from([(
        before.manifest.entries["bad.rs"].digest.clone(),
        FileContent::Text("fn a() {}\n".to_owned()),
    )]);
    let report = diff_snapshots(root, &before, &after, &mut |digest| blobs.remove(digest));
    assert!(matches!(
        &report.files[0].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::NonText,
            ..
        }
    ));
}

#[test]
fn java_overload_removal_and_insertion_do_not_shift_subsequent_overloads() {
    let java_before = "\
class App {
  void log(int x) { System.out.println(x); }
  void log(String s) { System.out.println(s); }
}
";
    let java_removed = "\
class App {
  void log(String s) { System.out.println(s); }
}
";
    let FileSymbolDetail::Symbols {
        added,
        removed,
        changed,
        ..
    } = diff_file_symbols("java", Some(java_before), Some(java_removed)).expect("removal diff")
    else {
        panic!("expected symbols");
    };
    assert!(added.is_empty());
    assert!(!changed.iter().any(|c| c.name == "log"));
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].name, "log");
    assert_eq!(removed[0].change, SymbolChangeKind::Removed);
    assert_eq!(removed[0].before_lines, Some((2, 2)));

    let java_inserted = "\
class App {
  void log(boolean b) { System.out.println(b); }
  void log(int x) { System.out.println(x); }
  void log(String s) { System.out.println(s + \"!\"); }
}
";
    let FileSymbolDetail::Symbols {
        added,
        removed,
        changed,
        ..
    } = diff_file_symbols("java", Some(java_before), Some(java_inserted)).expect("insert diff")
    else {
        panic!("expected symbols");
    };
    assert!(removed.is_empty());
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].name, "log");
    assert_eq!(added[0].change, SymbolChangeKind::Added);
    assert_eq!(added[0].after_lines, Some((2, 2)));

    let log_changed: Vec<_> = changed.iter().filter(|c| c.name == "log").collect();
    assert_eq!(log_changed.len(), 1);
    assert_eq!(log_changed[0].change, SymbolChangeKind::BodyChanged);
    assert_eq!(log_changed[0].before_lines, Some((3, 3)));
    assert_eq!(log_changed[0].after_lines, Some((4, 4)));
}

#[test]
fn rust_multiple_modules_and_impl_blocks_omit_unchanged_same_named_symbols() {
    let mods_before = "\
mod a {
    fn run() { let _ = 1; }
}
mod b {
    fn run() { let _ = 2; }
}
";
    let mods_after = "\
mod a {
}
mod b {
    fn run() { let _ = 2; }
}
";
    let FileSymbolDetail::Symbols {
        added,
        removed,
        changed,
        ..
    } = diff_file_symbols("rust", Some(mods_before), Some(mods_after)).expect("mod diff")
    else {
        panic!("expected symbols");
    };
    assert!(added.is_empty());
    assert!(!changed.iter().any(|c| c.name == "run"));
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].name, "run");
    assert_eq!(removed[0].change, SymbolChangeKind::Removed);
    assert_eq!(removed[0].before_lines, Some((2, 2)));

    let impls_before = "\
struct Job;
impl Job {
    fn run(&self) -> i32 { 1 }
}
impl Job {
    fn run(&self) -> i32 { 2 }
}
";
    let impls_after = "\
struct Job;
impl Job {
}
impl Job {
    fn run(&self) -> i32 { 2 }
}
";
    let FileSymbolDetail::Symbols {
        added,
        removed,
        changed,
        ..
    } = diff_file_symbols("rust", Some(impls_before), Some(impls_after)).expect("impl diff")
    else {
        panic!("expected symbols");
    };
    assert!(added.is_empty());
    assert!(changed.is_empty());
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].name, "Job::run");
    assert_eq!(removed[0].change, SymbolChangeKind::Removed);
    assert_eq!(removed[0].before_lines, Some((3, 3)));
}

#[test]
fn oversized_missing_text_entries_report_blob_limit_while_small_entries_keep_history_message() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join(".git")).expect("git");

    let oversized = "fn huge() {}\n".repeat(SnapshotBlobStore::MAX_FILE_BYTES / 10 + 100);
    assert!(oversized.len() > SnapshotBlobStore::MAX_FILE_BYTES);

    fs::write(root.join("shrink.rs"), &oversized).expect("shrink before");
    fs::write(root.join("grow.rs"), "fn tiny() {}\n").expect("grow before");
    fs::write(root.join("small_unretained.rs"), "fn s1() {}\n").expect("small before");
    let before = SourceSnapshot::capture(root, SelectionPolicy::default()).expect("before");

    let blobs = HashMap::from([(
        before.manifest.entries["grow.rs"].digest.clone(),
        FileContent::Text("fn tiny() {}\n".to_owned()),
    )]);

    fs::write(root.join("shrink.rs"), "fn shrunk() {}\n").expect("shrink after");
    fs::write(root.join("grow.rs"), &oversized).expect("grow after");
    fs::write(root.join("small_unretained.rs"), "fn s2() {}\n").expect("small after");
    fs::write(root.join("small_later.rs"), "fn l1() {}\n").expect("later");
    let after = SourceSnapshot::capture(root, SelectionPolicy::default()).expect("after");

    // Mutate small_later.rs after `after` capture so its `after` digest cannot be read live.
    fs::write(root.join("small_later.rs"), "fn l2() {}\n").expect("later drift");

    let report = diff_snapshots(root, &before, &after, &mut |digest| {
        blobs.get(digest).cloned()
    });
    let by_path: HashMap<_, _> = report.files.iter().map(|f| (f.path.as_str(), f)).collect();

    assert_eq!(
        by_path["shrink.rs"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingEarlierContent,
            message: "earlier file content exceeds the 1 MiB blob size limit and is unavailable; reporting change at file level".to_owned(),
        }
    );
    assert_eq!(
        by_path["grow.rs"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingLaterContent,
            message: "later file content exceeds the 1 MiB blob size limit and is unavailable; reporting change at file level".to_owned(),
        }
    );
    assert_eq!(
        by_path["small_unretained.rs"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingEarlierContent,
            message: "earlier file content is not available (snapshot was not retained with content and digest is absent from workspace history); reporting change at file level".to_owned(),
        }
    );
    assert_eq!(
        by_path["small_later.rs"].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingLaterContent,
            message: "later file content is not available (snapshot was not retained with content and digest is absent from workspace history); reporting change at file level".to_owned(),
        }
    );
}
