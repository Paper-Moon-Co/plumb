use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use plumb::config::Config;
use plumb::export;
use plumb::serve;
use serde_json::{json, Value};
use tempfile::TempDir;

fn st(status: &str, text: &str, cites: Vec<Value>) -> Value {
    json!({"status": status, "text": text, "citations": cites})
}

fn cite(path: &str, quote: &str) -> Value {
    json!({"path": path, "start_line": 1, "end_line": 2, "quote": quote})
}

fn put(dir: &Path, name: &str, v: Value) {
    fs::write(dir.join(name), serde_json::to_string_pretty(&v).unwrap()).unwrap();
}

/// A result folder for the invented bakery, as a run would leave it.
fn bakery(steps: bool, quote: &str, terms: &[&str]) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let d = tmp.path();
    let part = |name: &str, kind: &str| {
        json!({"name": name, "kind": kind,
          "does": st("stated", "Takes orders.", vec![cite("README.md", quote)]),
          "problem": st("unknown", "Not known.", vec![]),
          "why": st("unknown", "", vec![]),
          "runs": ["R1"], "guards": [], "confirmed": false, "carried": false})
    };
    put(
        d,
        "build.json",
        json!({"commit": "0123456789abcdef0123456789abcdef01234567", "snapshot": "s",
          "model": "test model", "cost_usd": 1.5,
          "x": st("inferred", "Crumb & Co. bakes to order.", vec![cite("README.md", quote)]),
          "p": st("unknown", "", vec![]), "q": st("unknown", "", vec![]),
          "parts": [part("Orders intake", "code"), part("Ovens", "infrastructure"), part("Rejected thing", "people")],
          "gaps": [st("inferred", "The README and the ovens file disagree.", vec![cite("README.md", quote)])],
          "questions": ["Who owns the ovens?"], "dropped": [], "bad_citations": [],
          "inferred_reasons_dropped": 0}),
    );
    put(
        d,
        "manifest.json",
        json!({"repo": "/Users/someone/code/crumb", "commit": "0123456789abcdef", "config": null,
          "client_terms": terms, "exclude_globs": [], "files": [], "excluded": [],
          "masked": {"client": 2, "email": 0, "secret": 0}, "masked_by_file": {}}),
    );
    put(
        d,
        "gather.json",
        json!({"name": "crumb", "commit": "0123456789abcdef", "documents": [],
          "history": {"commits": 10, "shown": 10, "omitted": 0, "first": "2026-01-01", "last": "2026-02-01", "subjects": []},
          "runnables": [{"id": "R1", "kind": "command", "name": "bake", "path": "bake.py", "line": 1},
                        {"id": "R2", "kind": "command", "name": "wash", "path": "wash.py", "line": 1}],
          "guards": [], "outline": {}}),
    );
    put(
        d,
        "relations_computed.json",
        json!({"method": "m", "commit": "0123456789abcdef", "min_cochange": 5, "unowned_files": 0,
          "shared_files": 0, "skipped_commits": 0, "notes": [],
          "parts": [{"name": "Orders intake", "files": ["a.py", "b.py"], "commits": 9, "hot": [["a.py", 4]]}],
          "imports": [{"from": "Orders intake", "to": "Ovens", "edges": 2,
            "examples": [{"path": "a.py", "line": 3, "target": "ovens.py"}]}],
          "cochange": [{"a": "Orders intake", "b": "Ovens", "commits": 6, "a_commits": 9, "b_commits": 8, "degree": 70}],
          "shared_names": [], "ranking": []}),
    );
    if steps {
        let rel = |to: &str, kind: &str| {
            json!({"from": "Orders intake", "to": to, "kind": kind,
              "statement": st("stated", "Orders go to the ovens.", vec![cite("README.md", quote)])})
        };
        put(
            d,
            "steps.json",
            json!({"commit": "0123456789abcdef", "snapshot": "s", "model": "test model",
              "cap_usd": 5.0, "spent_usd": 2.25, "calls": 3, "stopped": null,
              "parts": [{"part": "Orders intake", "state": "done", "note": "",
                "steps": [{"verb": "receive", "nouns": ["order"],
                  "statement": st("stated", "An order arrives.", vec![cite("README.md", quote)])}],
                "relations": [rel("Ovens", "hands-over"), rel("Nowhere", "hands-over")]}],
              "cross": [], "cross_note": "", "dropped": [], "bad_citations": []}),
        );
        put(
            d,
            "corrections.json",
            json!({"parts": {"orders intake": {"name": "Orders intake", "confirmed": true, "rejected": false, "edited": "Takes orders from the counter and the web."},
                              "rejected thing": {"name": "Rejected thing", "confirmed": false, "rejected": true, "edited": null}}}),
        );
    }
    tmp
}

const QUOTE: &str = "Crumb & Co. takes orders online.";

fn run(d: &Path) -> Result<Value, String> {
    let out = d.join("graph.json");
    export::export(d, Some(&out), &Config::default())?;
    Ok(serde_json::from_str(&fs::read_to_string(out).unwrap()).unwrap())
}

#[test]
fn export_has_the_shape_the_viewer_needs() {
    let tmp = bakery(true, QUOTE, &["acme"]);
    let g = run(tmp.path()).unwrap();
    assert_eq!(g["schema"], export::SCHEMA);
    let gen = &g["generated"];
    assert_eq!(gen["commit_short"], "0123456");
    assert_eq!(gen["model"], "test model");
    assert_eq!(gen["spend_usd"], 3.75);
    assert_eq!(gen["plumb"], env!("CARGO_PKG_VERSION"));
    assert!(gen["exported"].as_str().unwrap().starts_with("20"));
    assert_eq!(g["parts"].as_array().unwrap().len(), 3);
    let p = &g["parts"][0];
    assert_eq!(p["group"], "business");
    assert_eq!(g["parts"][1]["group"], "infra");
    assert_eq!(p["steps"][0]["verb"], "receive");
    assert_eq!(p["steps"][0]["c"][0]["p"], "README.md");
    assert_eq!(p["steps"][0]["c"][0]["l"], "1-2");
    // a relation to a part that does not exist is left out and counted
    assert_eq!(p["rels"].as_array().unwrap().len(), 1);
    assert_eq!(g["counts"]["relations_skipped"], 1);
    assert_eq!(p["files"], 2);
    assert_eq!(g["imports"][0]["edges"], 2);
    assert_eq!(g["unplaced"]["runs"], 1);
    assert_eq!(g["unplaced"]["of_runs"], 2);
    assert_eq!(g["reasons"]["problem"]["unknown"], 2);
    assert_eq!(g["gaps"].as_array().unwrap().len(), 1);
    assert_eq!(g["questions"][0], "Who owns the ovens?");
    assert_eq!(g["steps_done"], true);
    // the owner's corrections are marked
    assert_eq!(p["owner"]["confirmed"], true);
    assert!(p["owner"]["edited"].as_str().unwrap().contains("counter"));
    assert_eq!(g["parts"][2]["owner"]["rejected"], true);
}

#[test]
fn export_refuses_when_a_client_term_survives() {
    // the manifest lists the term, but one quote still carries it
    let tmp = bakery(true, "Orders for Acme Bakeries come first.", &["acme"]);
    let before = tmp.path().join("graph.json");
    let err = run(tmp.path()).unwrap_err();
    assert!(err.contains("refusing to write"), "{err}");
    assert!(!err.to_lowercase().contains("acme"), "{err}");
    assert!(!before.exists());
    // a term only in the config is caught too
    let tmp = bakery(true, "Orders for Beta Cakes come first.", &[]);
    let cfg = Config {
        client_terms: vec!["beta cakes".into()],
        ..Config::default()
    };
    assert!(export::export(tmp.path(), None, &cfg).is_err());
    assert!(!tmp.path().join("graph.json").exists());
}

#[test]
fn export_has_no_machine_paths() {
    let tmp = bakery(true, QUOTE, &[]);
    let g = run(tmp.path()).unwrap();
    let text = g.to_string();
    assert!(!text.contains(tmp.path().to_str().unwrap()));
    assert!(!text.contains("/Users/someone"));
    if let Some(h) = std::env::var_os("HOME") {
        let h = h.to_string_lossy().into_owned();
        if h.len() > 3 {
            assert!(!text.contains(&h));
        }
    }
    // a citation with an absolute path is refused
    let tmp = bakery(true, QUOTE, &[]);
    let mut b: Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join("build.json")).unwrap()).unwrap();
    b["x"]["citations"][0]["path"] = "/etc/passwd".into();
    put(tmp.path(), "build.json", b);
    assert!(run(tmp.path()).is_err());
}

#[test]
fn export_with_only_step_two_says_steps_are_not_worked_out() {
    let tmp = bakery(false, QUOTE, &[]);
    let g = run(tmp.path()).unwrap();
    assert_eq!(g["steps_done"], false);
    let p = &g["parts"][0];
    assert_eq!(p["steps_state"], "missing");
    assert_eq!(p["steps_note"], "steps: not yet worked out");
    assert!(p["steps"].as_array().unwrap().is_empty());
    assert!(g["generated"]["steps_built"].is_null());
    assert_eq!(g["parts"].as_array().unwrap().len(), 3);
}

// ---------- serve ----------

struct Running {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            h.join().unwrap();
        }
    }
}

fn start(file: &Path) -> Running {
    let server = serve::bind(file, 0).unwrap();
    assert!(server.addr().ip().is_loopback());
    let port = server.addr().port();
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let handle = std::thread::spawn(move || server.run(&s2).unwrap());
    Running {
        port,
        stop,
        handle: Some(handle),
    }
}

fn request(port: u16, raw: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let code = head.split(' ').nth(1).unwrap().parse().unwrap();
    (code, head.to_string(), body.to_string())
}

fn get(port: u16, path: &str) -> (u16, String, String) {
    request(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
    )
}

fn graph_file() -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let f = tmp.path().join("graph.json");
    fs::write(&f, r#"{"schema":1,"parts":[]}"#).unwrap();
    (tmp, f)
}

#[test]
fn serve_answers_the_page_and_the_graph_and_nothing_else() {
    let (_tmp, f) = graph_file();
    let r = start(&f);
    let (code, head, body) = get(r.port, "/graph.json");
    assert_eq!(code, 200);
    assert_eq!(body, r#"{"schema":1,"parts":[]}"#);
    let lower = head.to_lowercase();
    assert!(lower.contains("content-security-policy: default-src 'self'"));
    assert!(lower.contains("x-content-type-options: nosniff"));
    assert!(lower.contains("cache-control: no-store"));
    assert!(!lower.contains("access-control-"));
    let (code, _, body) = get(r.port, "/");
    assert_eq!(code, 200);
    assert!(body.contains("<title>plumb"));
    for path in [
        "/../etc/passwd",
        "/src/main.rs",
        "/%2e%2e/etc/passwd",
        "/..%2fetc%2fpasswd",
        "/graph.json/",
        "/graph.json/../Cargo.toml",
        "/index.html",
        "/mock/sample-data.json",
        "//etc/passwd",
        "/favicon.ico",
    ] {
        assert_eq!(get(r.port, path).0, 404, "{path}");
    }
    // HEAD has no body
    let (code, head, body) = request(
        r.port,
        &format!(
            "HEAD /graph.json HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
            r.port
        ),
    );
    assert_eq!(code, 200);
    assert!(head.contains("Content-Length: 23"));
    assert!(body.is_empty());
}

#[test]
fn serve_refuses_other_methods_and_wrong_hosts() {
    let (_tmp, f) = graph_file();
    let r = start(&f);
    for m in ["POST", "PUT", "DELETE", "OPTIONS", "PATCH"] {
        let (code, head, _) = request(
            r.port,
            &format!(
                "{m} /graph.json HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\n\r\n",
                r.port
            ),
        );
        assert_eq!(code, 405, "{m}");
        assert!(head.contains("Allow: GET, HEAD"));
    }
    for host in [
        "evil.example",
        "evil.example:80",
        "127.0.0.1.evil.example",
        "localhost:1",
    ] {
        let (code, _, body) = request(
            r.port,
            &format!("GET /graph.json HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        );
        assert_eq!(code, 403, "{host}");
        assert!(!body.contains("schema"));
    }
    // no Host at all
    assert_eq!(request(r.port, "GET /graph.json HTTP/1.1\r\n\r\n").0, 403);
    // junk
    assert_eq!(request(r.port, "hello\r\n\r\n").0, 400);
}

#[test]
fn serve_binds_loopback_only_and_reads_the_file_again_when_it_changes() {
    let (_tmp, f) = graph_file();
    let r = start(&f);
    // only the loopback address answers; there is no other bind option
    let (code, _, _) = get(r.port, "/graph.json");
    assert_eq!(code, 200);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(&f, r#"{"schema":1,"parts":[],"again":true}"#).unwrap();
    assert!(get(r.port, "/graph.json").2.contains("again"));
    // a broken file keeps the last good copy
    fs::write(&f, "{not json").unwrap();
    assert!(get(r.port, "/graph.json").2.contains("again"));
}

#[test]
fn serve_refuses_a_file_that_is_not_a_graph() {
    let tmp = TempDir::new().unwrap();
    let f = tmp.path().join("x.json");
    fs::write(&f, "[1,2]").unwrap();
    assert!(serve::bind(&f, 0).is_err());
    fs::write(&f, "nope").unwrap();
    assert!(serve::bind(&f, 0).is_err());
    assert!(serve::bind(&tmp.path().join("missing.json"), 0).is_err());
}

#[test]
fn serve_survives_a_stalled_client() {
    let (_tmp, f) = graph_file();
    let r = start(&f);
    let _stalled = TcpStream::connect(("127.0.0.1", r.port)).unwrap();
    let mut half = TcpStream::connect(("127.0.0.1", r.port)).unwrap();
    half.write_all(b"GET /graph.json HT").unwrap();
    assert_eq!(get(r.port, "/graph.json").0, 200);
}
