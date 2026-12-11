//! Every Rust block on the docs site is a doctest.
//!
//! `src/docs_site.rs` includes each page with Rust on it under `cfg(doctest)`.
//! These tests compare its `page!` list with the pages on disk, and each page's
//! Rust blocks with the doctests rustdoc lists for it, so a page nobody wired
//! in, or a block rustdoc cannot see (one indented under a `!!!` box), fails.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One `page!` call in `src/docs_site.rs`.
struct Page {
    item: String,
    /// Relative to `docs/docs/`.
    path: String,
    /// The crate feature the include is gated on, if any.
    feature: Option<String>,
}

/// The crate's opt-in features, each with whether this test binary was
/// built with it: the doctest run it starts turns on the same ones.
const FEATURES: [(&str, bool); 3] = [
    ("jiff", cfg!(feature = "jiff")),
    ("chrono", cfg!(feature = "chrono")),
    ("serde", cfg!(feature = "serde")),
];

impl Page {
    /// Whether this test binary was built with the page's feature, so the
    /// doctest run it starts includes the page.
    fn in_this_build(&self) -> bool {
        let Some(feature) = self.feature.as_deref() else {
            return true;
        };
        match FEATURES.iter().find(|(name, _)| *name == feature) {
            Some(&(_, on)) => on,
            None => panic!("page {} names an unknown feature {feature:?}", self.item),
        }
    }
}

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn docs_dir() -> PathBuf {
    manifest_dir().join("../docs/docs")
}

/// The `page!(Item, "path")` and `page!(Item, "path", feature = "f")` calls,
/// skipping the macro's own `page!($item, $path)`.
fn included_pages() -> Vec<Page> {
    let src = fs::read_to_string(manifest_dir().join("src/docs_site.rs")).unwrap();
    src.split("page!(")
        .skip(1)
        .filter_map(|call| call.split_once(");").map(|(args, _)| args))
        .filter(|args| !args.trim_start().starts_with('$'))
        .map(|args| {
            let mut parts = args.split(',').map(str::trim).filter(|p| !p.is_empty());
            let item = parts.next().unwrap().to_owned();
            let path = parts.next().unwrap().trim_matches('"').to_owned();
            let feature = parts.next().map(|f| {
                f.strip_prefix("feature = ")
                    .unwrap()
                    .trim_matches('"')
                    .to_owned()
            });
            Page {
                item,
                path,
                feature,
            }
        })
        .collect()
}

/// The fenced blocks rustdoc reads as Rust: a backtick or tilde fence whose
/// info string's first token is `rust`. A bare fence is Rust to rustdoc too;
/// the docs mark every non-Rust block (`text`, `sh`), so rustdoc's count then
/// exceeds this one.
fn rust_blocks(markdown: &str) -> usize {
    let mut count = 0;
    let mut open: Option<String> = None;
    for line in markdown.lines() {
        let line = line.trim_start();
        if let Some(fence) = &open {
            if line.trim_end() == fence {
                open = None;
            }
        } else {
            let marker = line.chars().next().filter(|&c| c == '`' || c == '~');
            let ticks = marker.map_or(0, |m| line.chars().take_while(|&c| c == m).count());
            if ticks >= 3 {
                let info = &line[ticks..];
                if info.split([' ', ',']).next() == Some("rust") {
                    count += 1;
                }
                open = Some(line[..ticks].to_owned());
            }
        }
    }
    count
}

/// Every page under `docs/docs/` with at least one Rust block, relative path
/// to block count.
fn pages_with_rust() -> BTreeMap<String, usize> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, usize>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if path.extension().is_some_and(|e| e == "md") {
                let blocks = rust_blocks(&fs::read_to_string(&path).unwrap());
                if blocks > 0 {
                    let rel = path.strip_prefix(root).unwrap().to_str().unwrap();
                    out.insert(rel.replace('\\', "/"), blocks);
                }
            }
        }
    }
    let root = docs_dir();
    let mut out = BTreeMap::new();
    walk(&root, &root, &mut out);
    out
}

/// The doctests rustdoc lists for each page item, from a `--list` run with
/// this binary's features, in this binary's target directory: a run under
/// `cargo llvm-cov` builds in a directory of its own, and its instrumented
/// build would otherwise replace the plain one in `target/`.
fn listed_doctests() -> BTreeMap<String, usize> {
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap();
    let mut cmd = Command::new(env!("CARGO"));
    cmd.args(["test", "-p", "rayforce", "--doc", "--locked"]);
    cmd.arg("--no-default-features");
    cmd.arg("--target-dir").arg(target_dir);
    for (name, on) in FEATURES {
        if on {
            cmd.args(["--features", name]);
        }
    }
    let out = cmd.args(["--", "--list"]).output().unwrap();
    assert!(
        out.status.success(),
        "listing the doctests failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut listed = BTreeMap::new();
    // `rayforce/src/docs_site.rs - docs_site::Integers (line 20): test`
    for line in String::from_utf8(out.stdout).unwrap().lines() {
        let item = line
            .split_once(" - docs_site::")
            .and_then(|(_, rest)| rest.split_once(" (line "))
            .map(|(item, _)| item.to_owned());
        if let Some(item) = item {
            *listed.entry(item).or_insert(0) += 1;
        }
    }
    listed
}

#[test]
fn every_page_with_rust_is_included() {
    let on_disk = pages_with_rust();
    let pages = included_pages();
    let missing: Vec<_> = on_disk
        .keys()
        .filter(|path| !pages.iter().any(|p| &p.path == *path))
        .collect();
    assert!(
        missing.is_empty(),
        "pages with Rust that src/docs_site.rs does not include: {missing:?}"
    );
    for page in &pages {
        assert!(
            docs_dir().join(&page.path).is_file(),
            "src/docs_site.rs includes {}, which is not a page",
            page.path
        );
    }
}

#[test]
fn every_rust_block_is_a_doctest() {
    let pages = included_pages();
    let listed = listed_doctests();
    let mut mismatched = Vec::new();
    for page in &pages {
        let markdown = fs::read_to_string(docs_dir().join(&page.path)).unwrap();
        let blocks = if page.in_this_build() {
            rust_blocks(&markdown)
        } else {
            0
        };
        let doctests = listed.get(&page.item).copied().unwrap_or(0);
        if blocks != doctests {
            mismatched.push(format!(
                "{}: {blocks} Rust blocks, {doctests} doctests",
                page.path
            ));
        }
    }
    assert!(
        mismatched.is_empty(),
        "pages whose Rust blocks rustdoc did not all see:\n{}",
        mismatched.join("\n")
    );
}
