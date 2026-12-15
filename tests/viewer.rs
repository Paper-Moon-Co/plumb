//! The viewer page loads schema 1 and schema 2 graph files. Needs headless
//! Chrome; the test is skipped where it is not installed.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use plumb::serve;
use serde_json::{json, Value};
use tempfile::TempDir;

const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

fn dom(file: &Path) -> Option<String> {
    let server = serve::bind(file, 0).unwrap();
    let port = server.addr().port();
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let handle = std::thread::spawn(move || server.run(&s2).unwrap());
    let mut out = None;
    for _ in 0..3 {
        let profile = TempDir::new().unwrap();
        let run = Command::new(CHROME)
            .args(["--headless=new", "--disable-gpu", "--no-first-run"])
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .arg("--virtual-time-budget=4000")
            .arg("--dump-dom")
            .arg(format!("http://127.0.0.1:{port}/"))
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&run.stdout).into_owned();
        let settled = text.contains("data-ready=\"1\"") || text.contains("data-error");
        out = Some(text);
        if settled {
            break;
        }
    }
    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
    out
}

fn schema_one() -> Value {
    let st = |s: &str, t: &str| json!({"s": s, "t": t, "c": []});
    json!({"schema": 1, "generated": {"repo": "crumb"},
        "x": st("inferred", "Crumb & Co. bakes to order."), "p": st("unknown", ""), "q": st("unknown", ""),
        "parts": [{"name": "Orders intake", "short": "Orders intake", "kind": "code", "group": "business",
            "does": st("stated", "Takes orders."), "problem": st("unknown", ""), "why": st("unknown", ""),
            "steps": [], "rels": [], "owner": {}}],
        "cross": [], "imports": [], "cochange": [], "shared": [], "gaps": [],
        "questions": ["Who owns the ovens?"]})
}

#[test]
fn the_viewer_loads_schema_one_and_two_and_refuses_a_newer_one() {
    if !Path::new(CHROME).exists() {
        eprintln!("skipped: no headless Chrome");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let f = tmp.path().join("graph.json");

    fs::write(&f, schema_one().to_string()).unwrap();
    let Some(page) = dom(&f) else { return };
    assert!(
        page.contains("data-ready=\"1\""),
        "schema 1 loads: {}",
        &page[page.len().saturating_sub(600)..]
    );
    assert!(page.contains("<span>decisions: not yet found</span>"));
    assert!(page.contains("Who owns the ovens?"));
    assert!(page.contains("Orders intake"));

    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("mock/sample-data.json");
    let two: Value = serde_json::from_str(&fs::read_to_string(sample).unwrap()).unwrap();
    assert_eq!(two["schema"], 2);
    fs::write(&f, two.to_string()).unwrap();
    let page = dom(&f).unwrap();
    assert!(page.contains("data-ready=\"1\""), "schema 2 loads");
    assert!(page.contains("A decision") || page.contains("Decisions and bets"));
    assert!(page.contains("Counterfactual questions for you"));
    assert!(
        page.contains("Network rules"),
        "the gaps list the parts with no problem"
    );
    assert!(!page.contains("<span>decisions: not yet found</span>"));

    let mut three = two;
    three["schema"] = json!(3);
    fs::write(&f, three.to_string()).unwrap();
    let page = dom(&f).unwrap();
    assert!(
        page.contains("data-error") && page.contains("newer plumb"),
        "{}",
        &page[..page.len().min(300)]
    );
}
