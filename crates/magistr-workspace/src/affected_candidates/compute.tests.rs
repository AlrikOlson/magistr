use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::affected_candidates::classify::{
    classify_path, find_identifier_mentions, sibling_tests,
};
use crate::affected_candidates::live_corpus::LiveWorkspaceCorpus;
use crate::changed_symbols::{
    ChangedFileSymbols, ChangedSymbolsReport, FileLevelReason, FileSymbolDetail, SymbolChange,
    SymbolChangeKind, diff_snapshots,
};
use crate::contracts::{ErrorKind, Freshness};
use crate::index::{IndexOptions, WorkspaceIndex, watch::WatchMode};
use crate::query::import_links;
use crate::snapshot::{ChangeKind, SelectionPolicy, SourceSnapshot};
use crate::worker::{WorkerOptions, WorkerSupervisor};

#[derive(Default)]
struct MockCorpus {
    files: BTreeMap<String, MockFile>,
    defs: BTreeMap<String, Vec<CorpusDefinition>>,
    defs_truncated: BTreeSet<String>,
    probe_truncated: BTreeSet<String>,
    extra_probe_files: BTreeMap<String, Vec<String>>,
    unindexed_omitted: Option<(usize, usize)>,
    notes: Vec<String>,
}

struct MockFile {
    content: String,
    hash: Option<String>,
    imports: Vec<String>,
    junk: bool,
}

impl MockCorpus {
    fn add_file(&mut self, path: &str, content: &str, imports: &[&str]) -> &mut Self {
        self.files.insert(
            path.to_owned(),
            MockFile {
                content: content.to_owned(),
                hash: Some(format!("hash:{path}")),
                imports: imports.iter().map(|s| (*s).to_owned()).collect(),
                junk: false,
            },
        );
        self
    }

    fn add_def(&mut self, symbol: &str, path: &str, line: u32) -> &mut Self {
        let kind = if symbol.contains("::") {
            "method"
        } else {
            "function"
        };
        self.add_def_kind(symbol, kind, path, line)
    }

    fn add_def_kind(&mut self, symbol: &str, kind: &str, path: &str, line: u32) -> &mut Self {
        self.defs
            .entry(symbol.to_owned())
            .or_default()
            .push(CorpusDefinition {
                path: path.to_owned(),
                symbol_name: symbol.to_owned(),
                kind: kind.to_owned(),
                line,
            });
        self
    }
}

impl CandidateCorpus for MockCorpus {
    fn all_paths(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|(_, f)| !f.junk)
            .map(|(p, _)| p.clone())
            .collect()
    }

    fn file_source_snapshot(&self, path: &str) -> Option<(Option<String>, Option<String>)> {
        self.files
            .get(path)
            .map(|f| (f.hash.clone(), Some(f.content.clone())))
    }

    fn definitions(
        &self,
        symbol: &str,
        limit: usize,
    ) -> Result<(Vec<CorpusDefinition>, bool), WorkspaceError> {
        let mut rows = Vec::new();
        if symbol.contains("::") {
            if let Some(list) = self.defs.get(symbol) {
                rows.extend(list.iter().cloned());
            }
        } else {
            let suffix = format!("::{symbol}");
            for (name, list) in &self.defs {
                if name == symbol || name.ends_with(&suffix) {
                    rows.extend(list.iter().cloned());
                }
            }
        }
        rows.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.symbol_name.cmp(&b.symbol_name))
        });
        let truncated = self.defs_truncated.contains(symbol) || rows.len() > limit;
        rows.truncate(limit);
        Ok((rows, truncated))
    }

    fn mention_files(
        &self,
        query: &str,
        rarity_limit: usize,
    ) -> Result<CorpusMentionProbe, WorkspaceError> {
        let mut matched: Vec<String> = self
            .files
            .iter()
            .filter(|(_, file)| !file.junk && file.content.contains(query))
            .map(|(path, _)| path.clone())
            .collect();
        if let Some(extra) = self.extra_probe_files.get(query) {
            for path in extra {
                if !matched.contains(path) {
                    matched.push(path.clone());
                }
            }
        }
        let truncated = self.probe_truncated.contains(query) || matched.len() > rarity_limit;
        matched.truncate(rarity_limit);
        Ok(CorpusMentionProbe {
            files: matched,
            truncated,
            extra_notes: Vec::new(),
        })
    }

    fn read_file(&self, path: &str) -> Result<Option<CorpusFile>, WorkspaceError> {
        Ok(self.files.get(path).map(|f| CorpusFile {
            path: path.to_owned(),
            content: f.content.clone(),
            content_hash: f.hash.clone(),
            imports: f.imports.clone(),
            junk: f.junk,
        }))
    }

    fn corpus_notes(&self) -> Vec<String> {
        self.notes.clone()
    }

    fn unindexed_omitted(&self) -> Option<(usize, usize)> {
        self.unindexed_omitted
    }
}

fn sym_change(name: &str, kind: &str, change: SymbolChangeKind) -> SymbolChange {
    SymbolChange {
        name: name.to_owned(),
        kind: kind.to_owned(),
        detail: None,
        change,
        before_lines: Some((1, 5)),
        after_lines: (change != SymbolChangeKind::Removed).then_some((1, 5)),
    }
}

fn report_for_file(
    path: &str,
    removed: Vec<SymbolChange>,
    changed: Vec<SymbolChange>,
    added: Vec<SymbolChange>,
) -> ChangedSymbolsReport {
    ChangedSymbolsReport {
        before_revision: "rev-before".into(),
        after_revision: "rev-after".into(),
        files: vec![ChangedFileSymbols {
            path: path.into(),
            kind: ChangeKind::Modified,
            before_hash: Some(format!("before:{path}")),
            after_hash: Some(format!("after:{path}")),
            detail: FileSymbolDetail::Symbols {
                language: "rust".into(),
                added,
                removed,
                changed,
            },
        }],
    }
}

fn assert_plain_language(text: &str) {
    for forbidden in [
        "Tier-1",
        "FTS",
        "CandidateConfidence",
        "BlockingMentionFanout",
        "ChangedSymbolsReport",
        "BoundKind",
    ] {
        assert!(
            !text.contains(forbidden),
            "internal jargon `{forbidden}` leaked into user-facing text: {text}"
        );
    }
}

#[test]
fn classify_path_distinguishes_source_test_and_doc_paths() {
    for path in [
        "src/lib.rs",
        "src/test.rs",
        "testing/a.ts",
        "src/Contest.java",
        "src/Latest.rs",
        "Makefile",
    ] {
        assert_eq!(classify_path(path), CandidateKind::Source, "{path}");
    }
    for path in [
        "tests/a.rs",
        "Tests/a.rs",
        "x/test/a.js",
        "src/foo/__tests__/bar.ts",
        "spec/a_spec.rb",
        "specs/api.md",
        "benches/bench.rs",
        "examples/demo.rs",
        "src/foo.test.ts",
        "src/foo.tests.rs",
        "src/foo.spec.tsx",
        "src/foo.specs.ts",
        "src/foo_test.go",
        "src/foo_tests.rs",
        "src/foo_spec.rb",
        "src/test_foo.py",
        "src/FooTest.java",
        "src/FooTests.cs",
        "src/FooSpec.ts",
        "docs/foo.test.MD",
    ] {
        assert_eq!(classify_path(path), CandidateKind::Test, "{path}");
    }
    for path in [
        "README.md",
        "docs/GUIDE.MD",
        "docs/page.mdx",
        "docs/intro.rst",
        "docs/manual.adoc",
        "docs/manual.asciidoc",
        "notes.txt",
        "notes.org",
        "docs/test_plan.md",
    ] {
        assert_eq!(classify_path(path), CandidateKind::Doc, "{path}");
    }
}

#[test]
fn sibling_tests_finds_companions_subdirs_mirrors_and_rust_path_attrs() {
    let all_paths: Vec<String> = [
        "src/auth/token.rs",
        "src/auth/token.tests.rs",
        "src/auth/token_test.rs",
        "src/auth/tests/token.rs",
        "src/auth/tests/token_tests.rs",
        "src/foo/bar.ts",
        "src/foo/bar.test.tsx",
        "src/foo/__tests__/bar.ts",
        "src/foo/mod.rs",
        "src/foo/mod.tests.rs",
        "src/User.java",
        "src/UserTest.java",
        "tests/auth/token.rs",
        "tests/auth/token_test.rs",
        "tests/token_helper.rs",
        "tests/foobar.rs",
        "tests/mod.rs",
        "tests/custom_suite.rs",
        "src/auth/extra.tests.rs",
        "src/auth/commented.tests.rs",
        "src/auth/helper.rs",
        "docs/token.md",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    let rs_src = "\
// #[path = \"commented.tests.rs\"]
let fake = \"#[path = \\\"commented.tests.rs\\\"]\";
#[path = \"helper.rs\"]
mod helper;
#[cfg(test)]
#[path = \"extra.tests.rs\"]
mod extra_tests;
#[cfg_attr(test, path = \"../../tests/custom_suite.rs\")]
mod custom_tests;
";
    assert_eq!(
        sibling_tests("src/auth/token.rs", Some(rs_src), &all_paths),
        vec![
            "src/auth/extra.tests.rs",
            "src/auth/tests/token.rs",
            "src/auth/tests/token_tests.rs",
            "src/auth/token.tests.rs",
            "src/auth/token_test.rs",
            "tests/auth/token.rs",
            "tests/auth/token_test.rs",
            "tests/custom_suite.rs",
        ]
    );
    assert_eq!(
        sibling_tests("src/foo/bar.ts", None, &all_paths),
        vec!["src/foo/__tests__/bar.ts", "src/foo/bar.test.tsx"]
    );
    assert_eq!(
        sibling_tests("src/foo/mod.rs", None, &all_paths),
        vec!["src/foo/mod.tests.rs"]
    );
    assert_eq!(
        sibling_tests("src/User.java", None, &all_paths),
        vec!["src/UserTest.java"]
    );
    assert!(sibling_tests("tests/auth/token.rs", None, &all_paths).is_empty());
    assert!(sibling_tests("docs/token.md", None, &all_paths).is_empty());
}

#[test]
fn find_identifier_mentions_respects_boundaries_utf16_columns_and_caps() {
    let text = "fn 😀alpha() {}\nlet alpha2 = 1;\nlet x = my_alpha + alpha(1);\nalpha();\n";
    let (locs, count, m_cap, l_cap) = find_identifier_mentions(text, "alpha", 50, 10);
    assert_eq!(count, 3);
    assert!(!m_cap);
    assert!(!l_cap);
    assert_eq!(locs[0].line, Some(1));
    assert_eq!(locs[0].column, Some(6)); // "fn " (3) + "😀" (2 UTF-16 code units) + 1
    assert_eq!(locs[1].line, Some(3));
    assert_eq!(locs[1].column, Some(20));
    assert_eq!(locs[2].line, Some(4));
    assert_eq!(locs[2].column, Some(1));

    let many = "alpha();\n".repeat(15);
    let (locs, count, m_cap, l_cap) = find_identifier_mentions(&many, "alpha", 10, 4);
    assert_eq!(locs.len(), 4);
    assert_eq!(count, 10);
    assert!(m_cap);
    assert!(l_cap);

    assert!(import_links("crate::auth::token", "auth"));
    assert!(!import_links("crate::auth2::token", "auth"));
}

#[test]
fn criterion1_code_test_and_doc_mentions_carry_exact_cause_location_and_confidence() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file("src/auth.rs", "pub fn verify_token() {}\n", &[])
        .add_file(
            "src/auth.tests.rs",
            "#[test]\nfn t() { verify_token(); }\n",
            &[],
        )
        .add_file(
            "src/handler.rs",
            "use crate::auth::verify_token;\nfn handle() { verify_token(); }\n",
            &["crate::auth::verify_token"],
        )
        .add_file(
            "tests/e2e_auth_test.rs",
            "fn e2e() { let _ = verify_token(); }\n",
            &[],
        )
        .add_file(
            "docs/auth.md",
            "Call `verify_token` before issuing a session.\n",
            &[],
        )
        .add_def("verify_token", "src/auth.rs", 1);

    let report = report_for_file(
        "src/auth.rs",
        vec![],
        vec![sym_change(
            "verify_token",
            "function",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    assert_eq!(out.before_revision, "rev-before");
    assert_eq!(out.after_revision, "rev-after");
    assert!(!out.truncated);
    assert!(out.bounds_reached.is_empty());
    assert!(out.shown.is_empty());
    assert_eq!(out.blocking.len(), 4);

    let sibling = &out.blocking[0];
    assert_eq!(sibling.path, "src/auth.tests.rs");
    assert_eq!(sibling.kind, CandidateKind::Test);
    assert_eq!(sibling.confidence, CandidateConfidence::High);
    assert!(sibling.sibling_test);
    assert_eq!(sibling.matches.len(), 2);
    assert_eq!(sibling.location.line, None);
    assert_eq!(sibling.matches[1].location.line, Some(2));
    assert_plain_language(&sibling.cause.reason);

    let e2e = out
        .blocking
        .iter()
        .find(|c| c.path == "tests/e2e_auth_test.rs")
        .expect("e2e test");
    assert_eq!(e2e.kind, CandidateKind::Test);
    assert_eq!(e2e.confidence, CandidateConfidence::Medium);
    assert!(!e2e.sibling_test);
    assert_eq!(e2e.location.line, Some(1));
    assert_eq!(e2e.location.column, Some(20));

    let handler = out
        .blocking
        .iter()
        .find(|c| c.path == "src/handler.rs")
        .expect("handler");
    assert_eq!(handler.kind, CandidateKind::Source);
    assert_eq!(handler.confidence, CandidateConfidence::High);
    assert_eq!(handler.cause.source_path, "src/auth.rs");
    assert_eq!(
        handler.cause.source_hash.as_deref(),
        Some("after:src/auth.rs")
    );
    assert_eq!(handler.cause.symbol.as_deref(), Some("verify_token"));
    assert_eq!(
        handler.cause.symbol_change,
        Some(SymbolChangeKind::SignatureChanged)
    );
    assert_eq!(handler.location.line, Some(1));
    assert_eq!(handler.location.column, Some(18));
    assert_eq!(
        handler.location.excerpt.as_deref(),
        Some("use crate::auth::verify_token;")
    );
    assert_eq!(handler.matches[0].locations.len(), 2);
    assert_eq!(handler.matches[0].locations[1].line, Some(2));
    assert_eq!(handler.matches[0].locations[1].column, Some(15));
    assert_eq!(handler.mention_count, 2);
    assert_eq!(handler.mention_file_count, Some(4));
    assert_eq!(handler.definition_count, Some(1));
    assert_plain_language(&handler.cause.reason);

    let doc = out
        .blocking
        .iter()
        .find(|c| c.path == "docs/auth.md")
        .expect("doc");
    assert_eq!(doc.kind, CandidateKind::Doc);
    assert_eq!(doc.confidence, CandidateConfidence::Medium);
    assert_eq!(doc.location.line, Some(1));
    assert_eq!(doc.location.column, Some(7));
}

#[test]
fn criterion2_fanout_over_limit_moves_to_shown_and_multi_def_ranks_rarest_first() {
    let mut corpus = MockCorpus::default();
    corpus.add_file(
        "src/core.rs",
        "pub fn hot_fn() {}\npub fn common() {}\npub fn rare() {}\n",
        &[],
    );
    corpus
        .add_def("hot_fn", "src/core.rs", 1)
        .add_def("common", "src/core.rs", 2)
        .add_def("common", "src/other.rs", 1)
        .add_def("rare", "src/core.rs", 3)
        .add_def("rare", "src/other2.rs", 1);

    for i in 0..11 {
        let p = format!("src/fanout_{i:02}.rs");
        corpus.add_file(&p, "fn f() { hot_fn(); }\n", &[]);
    }
    for i in 0..5 {
        let p = format!("src/common_use_{i:02}.rs");
        corpus.add_file(&p, "fn g() { common(); }\n", &[]);
    }
    corpus.add_file("src/rare_use.rs", "fn h() { rare(); }\n", &[]);

    let report = report_for_file(
        "src/core.rs",
        vec![],
        vec![
            sym_change("hot_fn", "function", SymbolChangeKind::BodyChanged),
            sym_change("common", "function", SymbolChangeKind::BodyChanged),
            sym_change("rare", "function", SymbolChangeKind::BodyChanged),
        ],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    assert!(out.blocking.is_empty());
    assert!(out.truncated);
    assert!(
        out.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::BlockingMentionFanout
                && b.subject.as_deref() == Some("hot_fn"))
    );
    assert_eq!(out.shown[0].path, "src/rare_use.rs");
    assert_eq!(out.shown[0].mention_file_count, Some(1));
    let first_common = out
        .shown
        .iter()
        .position(|c| c.path.starts_with("src/common_use_"))
        .expect("common");
    let first_hot = out
        .shown
        .iter()
        .position(|c| c.path.starts_with("src/fanout_"))
        .expect("hot");
    assert!(
        first_common < first_hot,
        "5-file multi-def ranks before 11-file fanout"
    );
}

#[test]
fn criterion2_removed_symbols_and_qualified_members_behave_accurately() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file(
            "src/owner.rs",
            "struct Owner;\nimpl Owner { fn unique_m() {} fn shared() {} }\n",
            &[],
        )
        .add_file(
            "src/other.rs",
            "struct Other;\nimpl Other { fn shared() {} }\n",
            &[],
        )
        .add_file(
            "src/call_unique.rs",
            "fn c(o: Owner) { o.unique_m(); }\n",
            &[],
        )
        .add_file("src/call_qual.rs", "fn q() { Owner::shared(); }\n", &[])
        .add_file("src/call_bare.rs", "fn b(x: Other) { x.shared(); }\n", &[])
        .add_file("src/call_removed.rs", "fn r() { vanished(); }\n", &[])
        .add_def("Owner::unique_m", "src/owner.rs", 2)
        .add_def("Owner::shared", "src/owner.rs", 2)
        .add_def("Other::shared", "src/other.rs", 2)
        // Stale index still has `vanished` only in `src/owner.rs`, no other defs.
        .add_def("vanished", "src/owner.rs", 10);

    let report = report_for_file(
        "src/owner.rs",
        vec![sym_change(
            "vanished",
            "function",
            SymbolChangeKind::Removed,
        )],
        vec![
            sym_change(
                "Owner::unique_m",
                "method",
                SymbolChangeKind::SignatureChanged,
            ),
            sym_change(
                "Owner::shared",
                "method",
                SymbolChangeKind::SignatureChanged,
            ),
        ],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    let blocking_paths: Vec<&str> = out.blocking.iter().map(|c| c.path.as_str()).collect();
    assert!(blocking_paths.contains(&"src/call_removed.rs"));
    assert!(blocking_paths.contains(&"src/call_unique.rs"));
    assert!(blocking_paths.contains(&"src/call_qual.rs"));
    assert!(!blocking_paths.contains(&"src/call_bare.rs"));

    let call_qual = out
        .blocking
        .iter()
        .find(|c| c.path == "src/call_qual.rs")
        .expect("qualified match");
    assert_eq!(call_qual.confidence, CandidateConfidence::High);
    assert_eq!(
        call_qual.matches.len(),
        1,
        "bare query skips path already matched by qualified query"
    );

    let call_bare = out
        .shown
        .iter()
        .find(|c| c.path == "src/call_bare.rs")
        .expect("bare supplementary shown match");
    assert_eq!(call_bare.disposition, CandidateDisposition::Shown);
    assert_eq!(call_bare.definition_count, Some(2));
}

#[test]
fn criterion2_sibling_test_blocks_even_when_source_is_file_level_only() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file("src/foo/bar.ts", "export const x = 1;\n", &[])
        .add_file("src/foo/__tests__/bar.ts", "test('x', () => {});\n", &[]);

    let report = ChangedSymbolsReport {
        before_revision: "b".into(),
        after_revision: "a".into(),
        files: vec![ChangedFileSymbols {
            path: "src/foo/bar.ts".into(),
            kind: ChangeKind::Modified,
            before_hash: Some("bh".into()),
            after_hash: Some("ah".into()),
            detail: FileSymbolDetail::FileLevel {
                reason: FileLevelReason::ParseFailed,
                message: "parse failed".into(),
            },
        }],
    };
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    assert_eq!(out.blocking.len(), 1);
    assert_eq!(out.blocking[0].path, "src/foo/__tests__/bar.ts");
    assert!(out.blocking[0].sibling_test);
    assert_eq!(out.blocking[0].confidence, CandidateConfidence::High);
    assert!(!out.notes.is_empty());
}

#[test]
fn criterion4_all_bound_kinds_engage_and_report_plain_messages() {
    // 1. ChangedSymbols priority & cap + CandidateFilesPerSymbol + MentionsPerFile + LocationsPerMatch
    let mut corpus = MockCorpus::default();
    corpus.add_file("src/src.rs", "fn a() {} fn b() {}\n", &[]);
    corpus
        .add_def("b", "src/src.rs", 1)
        .add_def("a", "src/src.rs", 1);
    corpus.add_file("src/aa_heavy.rs", &"b();\n".repeat(12), &["crate::src"]);
    corpus.add_file("src/c1.rs", "b();\n", &[]);
    corpus.add_file("src/c2.rs", "b();\n", &[]);
    corpus.add_file("src/a_only.rs", "a();\n", &[]);

    let report = report_for_file(
        "src/src.rs",
        vec![sym_change("b", "function", SymbolChangeKind::Removed)],
        vec![],
        vec![sym_change("a", "function", SymbolChangeKind::Added)],
    );
    let opts = AffectedCandidatesOptions {
        max_changed_symbols: 1,
        max_candidate_files_per_symbol: 2,
        max_mentions_per_file: 5,
        max_locations_per_match: 2,
        ..AffectedCandidatesOptions::default()
    };
    let out = compute_affected_candidates(&report, &corpus, &opts).expect("compute");
    assert!(out.truncated);
    assert!(
        out.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::ChangedSymbols)
    );
    assert!(
        out.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::CandidateFilesPerSymbol)
    );
    assert!(
        out.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::MentionsPerFile)
    );
    assert!(
        out.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::LocationsPerMatch)
    );
    // `Removed` (`b`) had higher priority than `Added` (`a`), so `a_only.rs` is not checked.
    assert!(out.blocking.iter().all(|c| c.path != "src/a_only.rs"));
    assert!(out.shown.iter().all(|c| c.path != "src/a_only.rs"));
    for bound in &out.bounds_reached {
        assert_plain_language(&bound.message);
    }

    // 2. ScanBytes + BlockingCandidates + ShownCandidates + truncated probe -> BlockingMentionFanout
    let mut corpus2 = MockCorpus::default();
    corpus2.add_file("src/s.rs", "fn blk() {} fn shw() {} fn trc() {}\n", &[]);
    corpus2
        .add_def("blk", "src/s.rs", 1)
        .add_def("shw", "src/s.rs", 1)
        .add_def("shw", "src/other.rs", 1)
        .add_def("trc", "src/s.rs", 1);
    corpus2.probe_truncated.insert("trc".into());
    corpus2.add_file("src/b1.rs", "blk();\n", &[]);
    corpus2.add_file("src/b2.rs", "blk();\n", &[]);
    corpus2.add_file("src/s1.rs", "shw();\n", &[]);
    corpus2.add_file("src/s2.rs", "shw();\n", &[]);
    corpus2.add_file("src/t1.rs", "trc(); // long padding\n", &[]);

    let report2 = report_for_file(
        "src/s.rs",
        vec![],
        vec![
            sym_change("blk", "function", SymbolChangeKind::SignatureChanged),
            sym_change("shw", "function", SymbolChangeKind::SignatureChanged),
            sym_change("trc", "function", SymbolChangeKind::SignatureChanged),
        ],
        vec![],
    );
    let opts2 = AffectedCandidatesOptions {
        max_blocking_candidates: 1,
        max_shown_candidates: 1,
        max_scan_bytes: 35,
        ..AffectedCandidatesOptions::default()
    };
    let out2 = compute_affected_candidates(&report2, &corpus2, &opts2).expect("compute");
    assert!(out2.truncated);
    assert_eq!(out2.blocking.len(), 1);
    assert_eq!(out2.shown.len(), 1);
    assert!(
        out2.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::BlockingCandidates)
    );
    assert!(
        out2.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::ShownCandidates)
    );
    assert!(
        out2.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::ScanBytes)
    );
    assert!(
        out2.bounds_reached
            .iter()
            .any(|b| b.kind == BoundKind::BlockingMentionFanout)
    );
    for bound in &out2.bounds_reached {
        assert_plain_language(&bound.message);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_workspace_corpus_handles_cold_fallback_warm_docs_and_unknown_scan() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let state = dir.path().join("state");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::create_dir_all(root.join("docs")).expect("docs");

    // 1. Cold index fallback on small repo (<= 256 files)
    let before_a = crate::file_content::FileContent::Text("pub fn alpha() {}\n".to_owned());
    let before_a_hash = before_a.content_hash();
    std::fs::write(root.join("src/a.rs"), before_a.as_bytes()).expect("a");
    std::fs::write(root.join("docs/guide.md"), "Read about alpha here.\n").expect("doc");
    let before = SourceSnapshot::capture(&root, SelectionPolicy::default()).expect("before");

    std::fs::write(root.join("src/a.rs"), "pub fn alpha(x: i32) -> i32 { x }\n").expect("a2");
    std::fs::write(root.join("src/a.tests.rs"), "#[test] fn t() {}\n").expect("a tests");
    std::fs::write(
        root.join("src/caller.rs"),
        "use crate::a::alpha;\nfn c() { let _ = alpha(1); }\n",
    )
    .expect("caller");
    let after = SourceSnapshot::capture(&root, SelectionPolicy::default()).expect("after");
    let diff = diff_snapshots(&root, &before, &after, &mut |digest| {
        (digest == before_a_hash).then(|| before_a.clone())
    });

    let worker = Arc::new(
        WorkerSupervisor::new(
            std::env::current_exe().expect("test exe"),
            WorkerOptions::default(),
        )
        .expect("worker"),
    );
    let mut cold_index = WorkspaceIndex::start(
        root.clone(),
        state.clone(),
        worker.clone(),
        IndexOptions {
            watch_mode: WatchMode::Off,
            network_override: Some("0".into()),
            ..IndexOptions::default()
        },
    )
    .expect("index");

    cold_index.shutdown().await.expect("shutdown");
    assert_eq!(cold_index.status().freshness, Freshness::Cold);
    let corpus =
        LiveWorkspaceCorpus::new(root.clone(), &cold_index, &after).expect("cold fallback");
    let out = compute_affected_candidates(&diff, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute cold");
    let paths: Vec<&str> = out.blocking.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        paths,
        vec!["src/a.tests.rs", "src/caller.rs", "docs/guide.md"]
    );
    assert!(!out.notes.is_empty());
    assert_plain_language(&out.notes[0]);

    // 2. Warm/warming index with indexed doc + supplemental scan of unknown .rs files
    let root2 = dir.path().join("root2");
    let state2 = dir.path().join("state2");
    std::fs::create_dir_all(root2.join("docs")).expect("docs2");
    std::fs::write(root2.join("docs/guide.md"), "Docs mention beta_fn.\n").expect("doc2");
    let mut index2 = WorkspaceIndex::start(
        root2.clone(),
        state2,
        worker,
        IndexOptions {
            watch_mode: WatchMode::Off,
            network_override: Some("0".into()),
            ..IndexOptions::default()
        },
    )
    .expect("index2");

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = index2.status();
            if status.tier == 1
                && status.generation >= 2
                && !status.building
                && !status.refresh_pending
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("index2 settles");
    assert_eq!(index2.status().tier, 1);

    std::fs::create_dir_all(root2.join("src")).expect("src2");
    let before_b = crate::file_content::FileContent::Text("pub fn beta_fn() {}\n".to_owned());
    let before_b_hash = before_b.content_hash();
    std::fs::write(root2.join("src/b.rs"), before_b.as_bytes()).expect("b1");
    let before2 = SourceSnapshot::capture(&root2, SelectionPolicy::default()).expect("before2");
    std::fs::write(
        root2.join("src/b.rs"),
        "pub fn beta_fn(n: i32) -> i32 { n }\n",
    )
    .expect("b2");
    std::fs::write(root2.join("src/b.tests.rs"), "#[test] fn t() {}\n").expect("b tests");
    std::fs::write(
        root2.join("src/caller.rs"),
        "use crate::b::beta_fn;\nfn use_b() { let _ = beta_fn(2); }\n",
    )
    .expect("caller2");
    let after2 = SourceSnapshot::capture(&root2, SelectionPolicy::default()).expect("after2");
    let diff2 = diff_snapshots(&root2, &before2, &after2, &mut |digest| {
        (digest == before_b_hash).then(|| before_b.clone())
    });

    let corpus2 = LiveWorkspaceCorpus::new(root2.clone(), &index2, &after2).expect("live corpus");
    let out2 = compute_affected_candidates(&diff2, &corpus2, &AffectedCandidatesOptions::default())
        .expect("compute live");
    let paths2: Vec<&str> = out2.blocking.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        paths2,
        vec!["src/b.tests.rs", "src/caller.rs", "docs/guide.md"]
    );
    index2.shutdown().await.expect("shutdown2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_workspace_corpus_refuses_large_cold_repo_and_notes_unknown_overflow() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("many");
    let state = dir.path().join("state");
    std::fs::create_dir_all(root.join("docs")).expect("docs");
    for i in 0..260 {
        std::fs::write(root.join(format!("docs/doc_{i:03}.md")), "note\n").expect("doc");
    }
    let after = SourceSnapshot::capture(&root, SelectionPolicy::default()).expect("after");

    let worker = Arc::new(
        WorkerSupervisor::new(
            std::env::current_exe().expect("test exe"),
            WorkerOptions::default(),
        )
        .expect("worker"),
    );
    // Start and immediately shut down so status is Cold with > 256 files.
    let mut index = WorkspaceIndex::start(
        root.clone(),
        state.clone(),
        worker.clone(),
        IndexOptions {
            watch_mode: WatchMode::Off,
            network_override: Some("0".into()),
            ..IndexOptions::default()
        },
    )
    .expect("index");
    index.shutdown().await.expect("shutdown");

    let err = match LiveWorkspaceCorpus::new(root.clone(), &index, &after) {
        Ok(_) => panic!("cold index over 256 files should refuse"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::IndexUnavailable);
    assert_plain_language(&err.message);

    // Warm index on empty dir, then add 70 unknown .md files -> omits 6 and requests refresh.
    let root2 = dir.path().join("root2");
    let state2 = dir.path().join("state2");
    std::fs::create_dir_all(&root2).expect("root2");
    let mut index2 = WorkspaceIndex::start(
        root2.clone(),
        state2,
        worker,
        IndexOptions {
            watch_mode: WatchMode::Off,
            network_override: Some("0".into()),
            ..IndexOptions::default()
        },
    )
    .expect("index2");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = index2.status();
            if status.tier == 1
                && status.generation >= 2
                && !status.building
                && !status.refresh_pending
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("index2 settles");
    assert_eq!(index2.status().tier, 1);

    for i in 0..70 {
        std::fs::write(root2.join(format!("u_{i:02}.md")), "text\n").expect("unknown");
    }
    let after2 = SourceSnapshot::capture(&root2, SelectionPolicy::default()).expect("after2");
    let corpus2 = LiveWorkspaceCorpus::new(root2, &index2, &after2).expect("live corpus2");
    let notes = corpus2.corpus_notes();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("6 unindexed file(s)"), "{notes:?}");
    assert_plain_language(&notes[0]);
    assert_eq!(corpus2.unindexed_omitted(), Some((64, 6)));
    assert!(index2.status().refresh_pending);
    index2.shutdown().await.expect("shutdown2");
}

#[test]
fn module_declaration_does_not_stop_method_change_from_blocking() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file(
            "src/service.rs",
            "struct Service;\nimpl Service { pub fn foo(&self) {} }\n",
            &[],
        )
        .add_file("src/lib.rs", "pub mod foo;\n", &[])
        .add_file("src/caller.rs", "fn call(s: &Service) { s.foo(); }\n", &[])
        .add_def_kind("Service::foo", "method", "src/service.rs", 2)
        .add_def_kind("foo", "module", "src/lib.rs", 1);

    let report = report_for_file(
        "src/service.rs",
        vec![],
        vec![sym_change(
            "Service::foo",
            "method",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    let caller = out
        .blocking
        .iter()
        .find(|c| c.path == "src/caller.rs")
        .expect("caller should block");
    assert_eq!(caller.definition_count, Some(1));
    assert_eq!(caller.cause.symbol.as_deref(), Some("Service::foo"));
    assert!(out.shown.is_empty());
}

#[test]
fn test_file_definition_does_not_stop_production_symbol_from_blocking() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file("src/foo.rs", "pub fn my_helper() {}\n", &[])
        .add_file("src/caller.rs", "fn use_it() { my_helper(); }\n", &[])
        .add_file("tests/helper_test.rs", "#[test]\nfn my_helper() {}\n", &[])
        .add_def_kind("my_helper", "function", "src/foo.rs", 1)
        .add_def_kind("my_helper", "function", "tests/helper_test.rs", 2);

    let report = report_for_file(
        "src/foo.rs",
        vec![],
        vec![sym_change(
            "my_helper",
            "function",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    let caller = out
        .blocking
        .iter()
        .find(|c| c.path == "src/caller.rs")
        .expect("caller should block");
    assert_eq!(caller.definition_count, Some(1));
    assert!(out.shown.is_empty());
}

#[test]
fn same_file_conditional_definitions_block_while_distinct_source_files_stay_shown() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file(
            "src/platform.rs",
            "#[cfg(unix)]\npub fn os_tick() {}\n#[cfg(windows)]\npub fn os_tick() {}\n",
            &[],
        )
        .add_file("src/user.rs", "fn run() { os_tick(); }\n", &[])
        .add_def_kind("os_tick", "function", "src/platform.rs", 2)
        .add_def_kind("os_tick", "function", "src/platform.rs", 4);

    let report = report_for_file(
        "src/platform.rs",
        vec![],
        vec![sym_change(
            "os_tick",
            "function",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute single-file conditional defs");

    assert_eq!(out.blocking.len(), 1);
    assert_eq!(out.blocking[0].path, "src/user.rs");
    assert_eq!(out.blocking[0].definition_count, Some(1));
    assert!(out.shown.is_empty());

    corpus
        .add_file("src/other_platform.rs", "pub fn os_tick() {}\n", &[])
        .add_def_kind("os_tick", "function", "src/other_platform.rs", 1);

    let out2 = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute multi-file defs");
    assert!(out2.blocking.is_empty());
    let user = out2
        .shown
        .iter()
        .find(|c| c.path == "src/user.rs")
        .expect("user should be shown");
    assert_eq!(user.definition_count, Some(2));
}

#[test]
fn an_added_symbol_is_listed_without_blocking() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file("src/api.rs", "pub fn fresh_fn() {}\n", &[])
        .add_file(
            "src/user.rs",
            "use crate::api::fresh_fn;\nfn r() { fresh_fn(); }\n",
            &["crate::api"],
        )
        .add_def("fresh_fn", "src/api.rs", 1);
    let report = report_for_file(
        "src/api.rs",
        vec![],
        vec![],
        vec![sym_change("fresh_fn", "function", SymbolChangeKind::Added)],
    );

    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    assert!(out.blocking.is_empty(), "{:?}", out.blocking);
    let user = out
        .shown
        .iter()
        .find(|c| c.path == "src/user.rs")
        .expect("the mention is still listed");
    assert_eq!(user.disposition, CandidateDisposition::Shown);
    assert_eq!(user.definition_count, Some(1));
}

#[test]
fn sort_matches_prefers_signature_changed_over_body_changed_on_ties() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file(
            "src/api.rs",
            "pub fn body_fn() {}\npub fn sig_fn() {}\n",
            &[],
        )
        .add_file(
            "src/caller.rs",
            "use crate::api::{body_fn, sig_fn};\nfn run() { body_fn(); sig_fn(); }\n",
            &["crate::api"],
        )
        .add_def("body_fn", "src/api.rs", 1)
        .add_def("sig_fn", "src/api.rs", 2);

    let report = report_for_file(
        "src/api.rs",
        vec![],
        vec![
            sym_change("body_fn", "function", SymbolChangeKind::BodyChanged),
            sym_change("sig_fn", "function", SymbolChangeKind::SignatureChanged),
        ],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    assert_eq!(out.blocking.len(), 1);
    let caller = &out.blocking[0];
    assert_eq!(caller.path, "src/caller.rs");
    assert_eq!(caller.cause.symbol.as_deref(), Some("sig_fn"));
    assert_eq!(
        caller.cause.symbol_change,
        Some(SymbolChangeKind::SignatureChanged)
    );
    assert_eq!(caller.matches.len(), 2);
    assert_eq!(caller.matches[0].cause.symbol.as_deref(), Some("sig_fn"));
    assert_eq!(caller.matches[1].cause.symbol.as_deref(), Some("body_fn"));
}

#[test]
fn same_file_distinct_qualified_methods_do_not_collapse_to_single_def() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file(
            "src/models.rs",
            "struct Foo;\nstruct Bar;\nimpl Foo { pub fn run(&self) {} }\nimpl Bar { pub fn run(&self) {} }\n",
            &[],
        )
        .add_file(
            "src/foo_caller.rs",
            "fn call_foo() { Foo::run(&Foo); }\n",
            &[],
        )
        .add_file(
            "src/bar_caller.rs",
            "fn call_bar(bar: &Bar) { bar.run(); }\n",
            &[],
        )
        .add_def_kind("Foo::run", "method", "src/models.rs", 3)
        .add_def_kind("Bar::run", "method", "src/models.rs", 4);

    let report = report_for_file(
        "src/models.rs",
        vec![],
        vec![sym_change(
            "Foo::run",
            "method",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    let blocking_paths: Vec<&str> = out.blocking.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(blocking_paths, vec!["src/foo_caller.rs"]);
    let bar_caller = out
        .shown
        .iter()
        .find(|c| c.path == "src/bar_caller.rs")
        .expect("bar_caller should stay shown, not blocking");
    assert_eq!(bar_caller.disposition, CandidateDisposition::Shown);
    assert_eq!(bar_caller.definition_count, Some(2));

    // Same check when Foo::run is removed while Bar::run remains in src/models.rs.
    let mut after_remove = MockCorpus::default();
    after_remove
        .add_file(
            "src/models.rs",
            "struct Foo;\nstruct Bar;\nimpl Bar { pub fn run(&self) {} }\n",
            &[],
        )
        .add_file(
            "src/foo_caller.rs",
            "fn call_foo() { Foo::run(&Foo); }\n",
            &[],
        )
        .add_file(
            "src/bar_caller.rs",
            "fn call_bar(bar: &Bar) { bar.run(); }\n",
            &[],
        )
        .add_def_kind("Bar::run", "method", "src/models.rs", 3);
    let removed_report = report_for_file(
        "src/models.rs",
        vec![sym_change("Foo::run", "method", SymbolChangeKind::Removed)],
        vec![],
        vec![],
    );
    let out_removed = compute_affected_candidates(
        &removed_report,
        &after_remove,
        &AffectedCandidatesOptions::default(),
    )
    .expect("compute removed");
    let removed_blocking: Vec<&str> = out_removed
        .blocking
        .iter()
        .map(|c| c.path.as_str())
        .collect();
    assert_eq!(removed_blocking, vec!["src/foo_caller.rs"]);
    let bar_removed = out_removed
        .shown
        .iter()
        .find(|c| c.path == "src/bar_caller.rs")
        .expect("bar_caller should stay shown after Foo::run removal");
    assert_eq!(bar_removed.definition_count, Some(2));
}

#[test]
fn unindexed_files_bound_reports_truncation_and_prevents_blocking_narrow_proof() {
    let mut corpus = MockCorpus {
        unindexed_omitted: Some((64, 5)),
        ..MockCorpus::default()
    };
    corpus
        .add_file("src/a.rs", "pub fn focus(x: i32) -> i32 { x }\n", &[])
        .add_file(
            "src/caller.rs",
            "use crate::a::focus;\nfn run() { let _ = focus(1); }\n",
            &["crate::a"],
        )
        .add_def("focus", "src/a.rs", 1);

    let report = report_for_file(
        "src/a.rs",
        vec![],
        vec![sym_change(
            "focus",
            "function",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let out = compute_affected_candidates(&report, &corpus, &AffectedCandidatesOptions::default())
        .expect("compute");

    assert!(out.truncated);
    assert!(out.blocking.is_empty());
    assert_eq!(out.shown.len(), 1);
    assert_eq!(out.shown[0].path, "src/caller.rs");
    assert_eq!(out.shown[0].disposition, CandidateDisposition::Shown);
    let unindexed = out
        .bounds_reached
        .iter()
        .find(|b| b.kind == BoundKind::UnindexedFiles)
        .expect("UnindexedFiles bound");
    assert_eq!(unindexed.limit, 64);
    assert_eq!(unindexed.kept, 64);
    assert_eq!(unindexed.omitted, Some(5));
    assert_plain_language(&unindexed.message);
    let fanout = out
        .bounds_reached
        .iter()
        .find(|b| b.kind == BoundKind::BlockingMentionFanout)
        .expect("BlockingMentionFanout bound");
    assert_plain_language(&fanout.message);
}

#[test]
fn probe_truncated_on_multi_def_symbol_within_candidate_cap_sets_truncated_and_bound() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file("src/a.rs", "// changed definition\n", &[])
        .add_file("src/b.rs", "pub fn shared_fn() {}\n", &[])
        .add_file("src/u1.rs", "fn u1() { shared_fn(); }\n", &[])
        .add_def("shared_fn", "src/a.rs", 1)
        .add_def("shared_fn", "src/b.rs", 1);
    corpus.probe_truncated.insert("shared_fn".into());

    let report = report_for_file(
        "src/a.rs",
        vec![],
        vec![sym_change(
            "shared_fn",
            "function",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let opts = AffectedCandidatesOptions::default();
    assert_eq!(opts.max_candidate_files_per_symbol, 200);
    let out = compute_affected_candidates(&report, &corpus, &opts).expect("compute");

    assert!(out.truncated);
    assert!(out.blocking.is_empty());
    assert_eq!(out.shown.len(), 2);
    assert!(
        out.bounds_reached
            .iter()
            .all(|b| b.kind != BoundKind::BlockingMentionFanout)
    );
    let bound = out
        .bounds_reached
        .iter()
        .find(|b| b.kind == BoundKind::CandidateFilesPerSymbol)
        .expect("CandidateFilesPerSymbol bound");
    assert_eq!(bound.limit, opts.max_rarity_probe_files);
    assert_eq!(bound.kept, 2);
    assert_eq!(bound.omitted, None);
    assert_eq!(bound.subject.as_deref(), Some("shared_fn"));
    assert_plain_language(&bound.message);
}

#[test]
fn probe_truncated_plus_candidate_cap_omits_exact_remainder_count() {
    let mut corpus = MockCorpus::default();
    corpus
        .add_file("src/a.rs", "// changed definition\n", &[])
        .add_def("hot_fn", "src/a.rs", 1);
    for idx in 1..=5 {
        corpus.add_file(
            &format!("src/c{idx}.rs"),
            "fn call_hot() { hot_fn(); }\n",
            &[],
        );
    }
    corpus.probe_truncated.insert("hot_fn".into());

    let report = report_for_file(
        "src/a.rs",
        vec![],
        vec![sym_change(
            "hot_fn",
            "function",
            SymbolChangeKind::SignatureChanged,
        )],
        vec![],
    );
    let opts = AffectedCandidatesOptions {
        max_candidate_files_per_symbol: 2,
        ..AffectedCandidatesOptions::default()
    };
    let out = compute_affected_candidates(&report, &corpus, &opts).expect("compute");

    assert!(out.truncated);
    let bound = out
        .bounds_reached
        .iter()
        .find(|b| b.kind == BoundKind::CandidateFilesPerSymbol)
        .expect("CandidateFilesPerSymbol bound");
    assert_eq!(bound.limit, 2);
    assert_eq!(bound.kept, 2);
    assert_eq!(bound.omitted, None);
    assert_eq!(bound.subject.as_deref(), Some("hot_fn"));
    assert!(!bound.message.contains("3 additional"));
    assert_plain_language(&bound.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_workspace_corpus_rarity_limit_zero_and_filtered_truncation_behave_accurately() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let state = dir.path().join("state");
    std::fs::create_dir_all(root.join("docs")).expect("docs");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(root.join("docs/live.md"), "Mentions indexed_sym.\n").expect("live");
    std::fs::write(root.join("docs/stale_1.md"), "Mentions filtered_sym.\n").expect("stale 1");
    std::fs::write(root.join("docs/stale_2.md"), "Mentions filtered_sym.\n").expect("stale 2");

    let worker = Arc::new(
        WorkerSupervisor::new(
            std::env::current_exe().expect("test exe"),
            WorkerOptions::default(),
        )
        .expect("worker"),
    );
    let mut index = WorkspaceIndex::start(
        root.clone(),
        state,
        worker,
        IndexOptions {
            watch_mode: WatchMode::Off,
            network_override: Some("0".into()),
            ..IndexOptions::default()
        },
    )
    .expect("index");

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = index.status();
            if status.tier == 1
                && status.generation >= 2
                && !status.building
                && !status.refresh_pending
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("index settles");

    // Remove the two `filtered_sym` docs after indexing, and add an unindexed file
    // mentioning `supp_sym`, then capture the live snapshot without waiting for refresh.
    std::fs::remove_file(root.join("docs/stale_1.md")).expect("rm stale 1");
    std::fs::remove_file(root.join("docs/stale_2.md")).expect("rm stale 2");
    std::fs::write(root.join("src/supp.rs"), "pub fn supp_sym() {}\n").expect("supp");
    let after = SourceSnapshot::capture(&root, SelectionPolicy::default()).expect("after");
    let corpus = LiveWorkspaceCorpus::new(root, &index, &after).expect("live corpus");
    assert!(
        corpus.corpus_notes().is_empty(),
        "must exercise live index mode, not cold fallback: {:?}",
        corpus.corpus_notes()
    );

    let indexed_zero = corpus
        .mention_files("indexed_sym", 0)
        .expect("indexed zero");
    assert!(indexed_zero.files.is_empty());
    assert!(indexed_zero.truncated);

    let supp_zero = corpus.mention_files("supp_sym", 0).expect("supp zero");
    assert!(supp_zero.files.is_empty());
    assert!(supp_zero.truncated);

    let missing_zero = corpus
        .mention_files("never_seen_symbol", 0)
        .expect("missing zero");
    assert!(missing_zero.files.is_empty());
    assert!(!missing_zero.truncated);

    let filtered_one = corpus
        .mention_files("filtered_sym", 1)
        .expect("filtered one");
    assert!(filtered_one.files.is_empty());
    assert!(filtered_one.truncated);

    index.shutdown().await.expect("shutdown");
}
