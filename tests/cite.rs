mod common;

use std::fs;

use common::*;
use plumb::cite::{Citation, Snapshot};

const TEXT: &str =
    "# Shop\nSells tea to offices.\n    Orders close at noon.\nDelivery is by bicycle.\n";

fn at(path: &str, start_line: usize, end_line: usize, quote: &str) -> Citation {
    Citation {
        path: path.into(),
        start_line,
        end_line,
        quote: quote.into(),
    }
}

fn snapshot() -> (tempfile::TempDir, std::path::PathBuf, Snapshot) {
    let (tmp, repo) = repo(&[
        ("README.md", TEXT),
        ("tenants/x.md", "Hidden tenant text.\n"),
    ]);
    let (out, manifest, _) = gather_into(&repo, &tmp.path().join("out"), config()).unwrap();
    let s = Snapshot::new(&out, &manifest);
    (tmp, out, s)
}

#[test]
fn keeps_exact_quotes_and_narrows_the_range() {
    let (_tmp, _, s) = snapshot();
    let c = s
        .check(&at("README.md", 2, 2, "Sells tea to offices."))
        .unwrap();
    assert_eq!((c.start_line, c.end_line), (2, 2));
    let c = s
        .check(&at("README.md", 1, 4, "Orders close at noon."))
        .unwrap();
    assert_eq!((c.start_line, c.end_line), (3, 3));
    let c = s
        .check(&at("README.md", 2, 3, "offices.\n    Orders close"))
        .unwrap();
    assert_eq!((c.start_line, c.end_line), (2, 3));
}

#[test]
fn rejects_wrong_lines() {
    let (_tmp, _, s) = snapshot();
    let quote = "Sells tea to offices.";
    for (a, b) in [
        (1, 1),
        (3, 4),
        (0, 2),
        (3, 2),
        (2, 5),
        (90, 91),
        (usize::MAX, usize::MAX),
    ] {
        assert!(s.check(&at("README.md", a, b, quote)).is_err(), "{a}-{b}");
    }
}

#[test]
fn rejects_altered_or_empty_quotes() {
    let (_tmp, _, s) = snapshot();
    for quote in [
        "Sells tea to Offices.",
        "Sells  tea to offices.",
        "Sells coffee to offices.",
        "offices. Orders close",
        "offices.\nOrders close",
        "tea",
        "",
        "        ",
    ] {
        assert!(s.check(&at("README.md", 2, 3, quote)).is_err(), "{quote:?}");
    }
}

#[test]
fn rejects_traversal_missing_and_excluded_files() {
    let (tmp, out, s) = snapshot();
    let quote = "Sells tea to offices.";
    put(tmp.path(), "outside.md", TEXT);
    let absolute = tmp.path().join("outside.md").to_string_lossy().into_owned();
    for path in [
        "../../outside.md",
        "../manifest.json",
        "./README.md",
        "x/../README.md",
        "readme.md",
        "nope.md",
        "/etc/passwd",
        &absolute,
    ] {
        assert!(s.check(&at(path, 2, 2, quote)).is_err(), "{path}");
    }
    assert!(s
        .check(&at("tenants/x.md", 1, 1, "Hidden tenant text."))
        .is_err());
    assert!(out.join("manifest.json").exists());
}

#[test]
fn rejects_a_file_changed_or_replaced_after_gathering() {
    let (tmp, out, s) = snapshot();
    let file = out.join("snapshot/README.md");
    let c = at("README.md", 2, 2, "Sells tea to offices.");
    fs::write(&file, "x\nSells tea to offices.\n").unwrap();
    assert!(s.check(&c).is_err());
    fs::remove_file(&file).unwrap();
    assert!(s.check(&c).is_err());
    put(tmp.path(), "outside.md", TEXT);
    std::os::unix::fs::symlink(tmp.path().join("outside.md"), &file).unwrap();
    assert!(s.check(&c).is_err());
}
