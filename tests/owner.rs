mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use common::*;
use plumb::corrections::Corrections;
use plumb::owner::{self, Owner};
use plumb::{decisions, propose, relate, serve};
use serde_json::{json, Value};
use tempfile::TempDir;

struct Running {
    port: u16,
    owner_file: PathBuf,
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
    let port = server.addr().port();
    let owner_file = server.owner_file().to_path_buf();
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let handle = std::thread::spawn(move || server.run(&s2).unwrap());
    Running {
        port,
        owner_file,
        stop,
        handle: Some(handle),
    }
}

fn request(port: u16, raw: &[u8]) -> (u16, String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let _ = s.write_all(raw);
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
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
    )
}

fn token(port: u16) -> String {
    let page = get(port, "/").2;
    let at = page
        .find("name=\"plumb-token\" content=\"")
        .expect("token in page")
        + "name=\"plumb-token\" content=\"".len();
    let t: String = page[at..].chars().take_while(|c| *c != '"').collect();
    assert!(
        t.len() >= 32 && t.chars().all(|c| c.is_ascii_hexdigit()),
        "{t}"
    );
    t
}

struct Put<'a> {
    path: &'a str,
    host: Option<String>,
    origin: Option<String>,
    token: Option<String>,
    content_type: Option<&'a str>,
    length: Option<usize>,
    body: Vec<u8>,
}

fn put(port: u16, tok: &str, body: Value) -> Put<'static> {
    Put {
        path: "/owner.json",
        host: Some(format!("127.0.0.1:{port}")),
        origin: Some(format!("http://127.0.0.1:{port}")),
        token: Some(tok.into()),
        content_type: Some("application/json"),
        length: None,
        body: body.to_string().into_bytes(),
    }
}

impl Put<'_> {
    fn send(&self, port: u16) -> (u16, String, String) {
        let mut raw = format!("PUT {} HTTP/1.1\r\n", self.path);
        if let Some(h) = &self.host {
            raw += &format!("Host: {h}\r\n");
        }
        if let Some(o) = &self.origin {
            raw += &format!("Origin: {o}\r\n");
        }
        if let Some(t) = &self.token {
            raw += &format!("X-Plumb-Token: {t}\r\n");
        }
        if let Some(c) = self.content_type {
            raw += &format!("Content-Type: {c}\r\n");
        }
        if let Some(n) = self.length.or(Some(self.body.len())) {
            raw += &format!("Content-Length: {n}\r\n");
        }
        raw += "\r\n";
        let mut bytes = raw.into_bytes();
        bytes.extend_from_slice(&self.body);
        request(port, &bytes)
    }
}

fn graph(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let f = dir.join("graph.json");
    fs::write(&f, r#"{"schema":2,"parts":[]}"#).unwrap();
    f
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn a_valid_write_is_saved_next_to_the_graph_file_and_read_back() {
    let tmp = TempDir::new().unwrap();
    let f = graph(&tmp.path().join("deep/folder"));
    let r = start(&f);
    assert_eq!(r.owner_file, f.with_file_name("graph.json.owner.json"));
    // nothing saved yet: an empty file is served
    let (code, head, body) = get(r.port, "/owner.json");
    assert_eq!(code, 200);
    assert!(head.contains("application/json"));
    let empty: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(empty["p"], "");
    assert!(!r.owner_file.exists());

    let tok = token(r.port);
    let body = json!({"v": 1, "p": "Orders get lost between text and paper.",
        "answers": {"c:11111111": "The regulars would stay."},
        "marks": {"part:orders intake": "confirm", "bet:B-1a2b3c4d": "reject"},
        "edits": {"part:orders intake": "Takes orders from the counter."}});
    let (code, _, resp) = put(r.port, &tok, body).send(r.port);
    assert_eq!(code, 200, "{resp}");
    assert!(r.owner_file.exists());
    let saved: Value = serde_json::from_str(&fs::read_to_string(&r.owner_file).unwrap()).unwrap();
    assert_eq!(saved["p"], "Orders get lost between text and paper.");
    assert_eq!(saved["marks"]["bet:B-1a2b3c4d"], "reject");
    assert_eq!(saved["answers"]["c:11111111"], "The regulars would stay.");
    let back: Value = serde_json::from_str(&get(r.port, "/owner.json").2).unwrap();
    assert_eq!(back, saved);
    // HEAD has no body
    let (code, head, body) = request(
        r.port,
        format!(
            "HEAD /owner.json HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
            r.port
        )
        .as_bytes(),
    );
    assert!(code == 200 && body.is_empty() && head.contains("Content-Length"));
    // the graph file is untouched, and nothing else was left in the folder
    assert_eq!(
        fs::read_to_string(&f).unwrap(),
        r#"{"schema":2,"parts":[]}"#
    );
    assert_eq!(
        names(f.parent().unwrap()),
        ["graph.json", "graph.json.owner.json"]
    );
    // localhost is an allowed origin too
    let mut p = put(r.port, &tok, json!({"p": "again"}));
    p.origin = Some(format!("http://localhost:{}", r.port));
    assert_eq!(p.send(r.port).0, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&get(r.port, "/owner.json").2).unwrap()["p"],
        "again"
    );
}

#[cfg(unix)]
#[test]
fn the_saved_file_is_private_and_replaces_an_open_one_atomically() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let f = graph(tmp.path());
    // an older, readable file is replaced by a private one
    let target = owner::path_for(&f);
    fs::write(&target, r#"{"v":1,"p":"old"}"#).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    let r = start(&f);
    let tok = token(r.port);
    assert_eq!(put(r.port, &tok, json!({"p": "new"})).send(r.port).0, 200);
    let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert!(fs::read_to_string(&target).unwrap().contains("new"));
    assert_eq!(
        names(tmp.path()).len(),
        2,
        "no temporary file is left behind"
    );
    // the helper alone: same result, and a failed write leaves the old file
    owner::write_private(&target, b"{\"v\":1}").unwrap();
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(owner::write_private(&tmp.path().join("missing/dir/x.json"), b"x").is_err());
    assert_eq!(fs::read(&target).unwrap(), b"{\"v\":1}");
}

#[test]
fn a_write_is_refused_without_the_right_origin_token_or_shape() {
    let tmp = TempDir::new().unwrap();
    let f = graph(tmp.path());
    let r = start(&f);
    let tok = token(r.port);
    let ok = |p: &Put| p.send(r.port).0;
    let base = || put(r.port, &tok, json!({"p": "x"}));

    // origin: missing, another site, another port, null, look-alikes
    for origin in [
        None,
        Some("http://evil.example".to_string()),
        Some("http://127.0.0.1:1".to_string()),
        Some("null".to_string()),
        Some(format!("https://127.0.0.1:{}", r.port)),
        Some(format!("http://127.0.0.1.evil.example:{}", r.port)),
    ] {
        let mut p = base();
        p.origin = origin.clone();
        assert_eq!(ok(&p), 403, "{origin:?}");
    }
    // token: missing, wrong, empty, right one with extra
    for t in [
        None,
        Some("0".repeat(48)),
        Some(String::new()),
        Some(format!("{tok}0")),
    ] {
        let mut p = base();
        p.token = t.clone();
        assert_eq!(ok(&p), 403, "{t:?}");
    }
    // host
    let mut p = base();
    p.host = Some("evil.example".into());
    assert_eq!(ok(&p), 403);
    p.host = None;
    assert_eq!(ok(&p), 403);
    // content type and length
    let mut p = base();
    p.content_type = Some("text/plain");
    assert_eq!(ok(&p), 415);
    p.content_type = None;
    assert_eq!(ok(&p), 415);
    // shape
    for bad in [
        json!([1, 2]),
        json!({"p": 5}),
        json!({"p": "x", "extra": 1}),
        json!({"answers": {"a": 5}}),
        json!({"answers": []}),
        json!({"marks": {"part:a": "maybe"}}),
        json!({"v": 2}),
        json!({"p": "x".repeat(owner::MAX_P + 1)}),
        json!({"answers": {"id": "x".repeat(owner::MAX_TEXT + 1)}}),
        json!({"answers": {"k".repeat(owner::MAX_ID + 1): "x"}}),
    ] {
        assert_eq!(base_with(r.port, &tok, bad.clone()), 400, "{bad}");
    }
    let mut p = base();
    p.body = b"{not json".to_vec();
    assert_eq!(ok(&p), 400);
    // too many entries
    let many: serde_json::Map<String, Value> = (0..=owner::MAX_ENTRIES)
        .map(|i| (format!("c:{i}"), json!("x")))
        .collect();
    assert_eq!(base_with(r.port, &tok, json!({"answers": many})), 400);
    // nothing was written by any of this
    assert!(!r.owner_file.exists());
    assert_eq!(names(tmp.path()), ["graph.json"]);
    // the right one still works afterwards
    assert_eq!(ok(&base()), 200);
}

fn base_with(port: u16, tok: &str, body: Value) -> u16 {
    put(port, tok, body).send(port).0
}

#[test]
fn a_write_over_64_kb_is_refused() {
    let tmp = TempDir::new().unwrap();
    let f = graph(tmp.path());
    let r = start(&f);
    let tok = token(r.port);
    // an honest length over the limit, with the whole body sent
    let mut p = put(r.port, &tok, json!({"p": "x"}));
    p.body = vec![b' '; owner::MAX_BODY + 1];
    let (code, _, _) = p.send(r.port);
    assert_eq!(code, 413);
    // a huge length with no body at all is refused before anything is read
    let mut p = put(r.port, &tok, json!({"p": "x"}));
    p.body = vec![];
    p.length = Some(10_000_000);
    assert_eq!(p.send(r.port).0, 413);
    // exactly at the limit is read (and then refused for its shape, not its size)
    let mut p = put(r.port, &tok, json!({"p": "x"}));
    p.body = vec![b' '; owner::MAX_BODY];
    assert_eq!(p.send(r.port).0, 400);
    // a length that is not a number, or two of them
    let raw = format!(
        "PUT /owner.json HTTP/1.1\r\nHost: 127.0.0.1:{0}\r\nOrigin: http://127.0.0.1:{0}\r\nX-Plumb-Token: {tok}\r\nContent-Type: application/json\r\nContent-Length: abc\r\n\r\n{{}}",
        r.port
    );
    assert_eq!(request(r.port, raw.as_bytes()).0, 411);
    let raw = raw.replace(
        "Content-Length: abc",
        "Content-Length: 2\r\nContent-Length: 2",
    );
    assert_eq!(request(r.port, raw.as_bytes()).0, 411);
    let raw = raw.replace(
        "Content-Length: 2\r\nContent-Length: 2",
        "Transfer-Encoding: chunked",
    );
    assert_eq!(request(r.port, raw.as_bytes()).0, 411);
    assert!(!r.owner_file.exists());
}

#[test]
fn only_owner_json_can_be_written_and_everything_else_stays_read_only() {
    let tmp = TempDir::new().unwrap();
    let f = graph(&tmp.path().join("g"));
    let r = start(&f);
    let tok = token(r.port);
    for path in [
        "/graph.json",
        "/",
        "/owner.json/",
        "/owner.json/../../x.json",
        "/../etc/passwd",
        "/%2e%2e/owner.json",
        "/other.json",
        "/owner.json.bak",
    ] {
        let mut p = put(r.port, &tok, json!({"p": "x"}));
        p.path = path;
        let (code, head, _) = p.send(r.port);
        assert_eq!(code, 405, "{path}");
        assert!(head.contains("Allow: GET, HEAD"));
        assert!(!head.contains("PUT"));
    }
    // other methods on /owner.json
    for m in ["POST", "DELETE", "PATCH", "OPTIONS"] {
        let (code, head, _) = request(
            r.port,
            format!(
                "{m} /owner.json HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\n\r\n",
                r.port
            )
            .as_bytes(),
        );
        assert_eq!(code, 405, "{m}");
        assert!(head.contains("Allow: GET, HEAD, PUT"));
    }
    // ids that look like paths are only keys in the saved JSON: nothing is created elsewhere
    let body = json!({"answers": {"../../escape": "x", "/etc/passwd": "y"},
                      "marks": {"part:../../x": "confirm"}});
    assert_eq!(put(r.port, &tok, body).send(r.port).0, 200);
    assert_eq!(
        names(f.parent().unwrap()),
        ["graph.json", "graph.json.owner.json"]
    );
    assert_eq!(names(tmp.path()), ["g"]);
    let saved: Value = serde_json::from_str(&fs::read_to_string(&r.owner_file).unwrap()).unwrap();
    assert_eq!(saved["answers"]["../../escape"], "x");
    // the token is not served anywhere but the page
    for path in ["/graph.json", "/owner.json"] {
        assert!(!get(r.port, path).2.contains(&tok));
    }
    // and a second run has another token
    let r2 = start(&f);
    assert_ne!(token(r2.port), tok);
    let mut p = put(r2.port, &tok, json!({"p": "x"}));
    p.origin = Some(format!("http://127.0.0.1:{}", r2.port));
    assert_eq!(
        p.send(r2.port).0,
        403,
        "a token from another run is no good"
    );
}

#[test]
fn control_characters_are_stripped_and_text_is_trimmed() {
    let o = Owner::validate(&json!({
        "p": "  The \u{7}problem\u{0} is\r\nhere \u{1b}[31m  ",
        "answers": {"a\u{7}b\n": "line one\nline two\u{8}", "empty": "   "},
        "marks": {"part:x": "", "part:y": "reject"},
    }))
    .unwrap();
    assert_eq!(o.p, "The problem is\nhere [31m");
    assert_eq!(o.answers.len(), 1);
    assert_eq!(o.answers["ab"], "line one\nline two");
    assert_eq!(o.marks["part:x"], "", "an empty mark clears an earlier one");
    assert_eq!(o.marks["part:y"], "reject");
    assert!(
        Owner::validate(&json!({"answers": {"\u{7}": "x"}})).is_err(),
        "an id with nothing left is refused"
    );
    // the page is a template: the server puts a per-run token in it
    assert!(serve::VIEWER.contains("__PLUMB_TOKEN__"));
}

// ---------- apply-owner ----------

fn built_folder() -> (TempDir, PathBuf) {
    let (tmp, repo) = repo(&[
        (
            "README.md",
            "# Crumb & Co.\nCrumb & Co. takes orders online.\n",
        ),
        ("src/orders.py", "if __name__ == \"__main__\":\n    pass\n"),
    ]);
    let out = tmp.path().join("out");
    gather_into(&repo, &out, config()).unwrap();
    let answer = json!({
        "x": unknown("?"), "p": unknown("?"), "q": unknown("?"),
        "parts": [{"name": "Orders", "kind": "code",
            "does": cited("Takes orders.", "README.md", 2, "takes orders online"),
            "problem": unknown("-"), "why_it_matters": unknown("-"), "runs": [], "guards": []}],
        "does_not_add_up": [], "questions": ["Who owns the ovens?"]
    });
    let built = propose::plan(&out, &config())
        .unwrap()
        .run(&Fake::new(answer), 1.0)
        .unwrap();
    let plan = propose::plan(&out, &config()).unwrap();
    let c = relate::compute(&out, plan.manifest_ref(), plan.gathered_ref(), &built, 5).unwrap();
    let model = Fake::by(|_, _| {
        json!({"decisions": [{"choice": stated("Orders go in one queue.", "README.md", 2, "takes orders online"),
            "alternatives": [], "reason": {"status": "unknown", "text": "", "citations": []},
            "expected": {"status": "unknown", "text": "", "citations": []},
            "fared": {"status": "unknown", "text": "", "citations": []},
            "parts": ["Orders"], "bet": "settled",
            "bet_basis": {"status": "unknown", "text": "", "citations": []}}],
            "questions": [], "problems": []})
    });
    decisions::run(
        &plan,
        &built,
        &c,
        &model,
        &plumb::steps::Options {
            max_usd: 5.0,
            parallel: 3,
            effort: None,
        },
    )
    .unwrap();
    (tmp, out)
}

fn plumb_bin(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_plumb"))
        .args(args)
        .env("HOME", "/nonexistent")
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn apply_owner_copies_the_problem_marks_and_answers_into_corrections() {
    let (_tmp, out) = built_folder();
    let d = decisions::load(&out).unwrap();
    let bet = d.decisions[0].id.clone();
    let owner_file = owner::path_for(&out.join("graph.json"));
    let write = |v: Value| fs::write(&owner_file, v.to_string()).unwrap();
    write(json!({"v": 1, "p": "Orders get lost.",
        "marks": {"part:orders": "confirm", format!("bet:{bet}"): "reject", "part:ghost": "reject", "bet:B-00000000": "confirm"},
        "edits": {"part:orders": "Takes orders at the counter."},
        "answers": {"c:11111111": "They stay.", "q:22222222": "Beth."}}));
    // the default file is <folder>/graph.json.owner.json
    let (ok, text) = plumb_bin(&["apply-owner", out.to_str().unwrap()]);
    assert!(ok, "{text}");
    assert!(
        text.contains("problem set")
            && text.contains("1 part marks")
            && text.contains("1 bet marks")
            && text.contains("2 answers"),
        "{text}"
    );
    assert!(
        text.contains("skipped part:ghost") && text.contains("skipped bet:B-00000000"),
        "{text}"
    );
    let c = Corrections::load(&out).unwrap();
    assert_eq!(c.problem_owner.as_deref(), Some("Orders get lost."));
    assert!(c.confirmed("Orders"));
    assert_eq!(
        c.part("Orders").unwrap().edited.as_deref(),
        Some("Takes orders at the counter.")
    );
    assert!(c.bet_rejected(&bet));
    assert_eq!(c.answers["c:11111111"], "They stay.");
    assert!(!c.parts.contains_key("ghost"));

    // the owner's P is first class in the report and the graph
    let md = fs::read_to_string(plumb::report::write(&out).unwrap()).unwrap();
    assert!(
        md.contains("Orders get lost. *(stated by the owner)*"),
        "{md}"
    );
    let (ok, text) = plumb_bin(&["export", out.to_str().unwrap()]);
    assert!(ok, "{text}");
    let g: Value =
        serde_json::from_str(&fs::read_to_string(out.join("graph.json")).unwrap()).unwrap();
    assert_eq!(
        (g["p"]["s"].as_str(), g["p"]["by"].as_str()),
        (Some("stated"), Some("owner"))
    );

    // an explicit file, a cleared mark, an unset problem
    let other = out.join("elsewhere.json");
    fs::write(
        &other,
        json!({"v": 1, "p": "", "marks": {"part:orders": ""}}).to_string(),
    )
    .unwrap();
    let (ok, text) = plumb_bin(&[
        "apply-owner",
        out.to_str().unwrap(),
        "--owner",
        other.to_str().unwrap(),
    ]);
    assert!(ok && text.contains("problem cleared"), "{text}");
    let c = Corrections::load(&out).unwrap();
    assert!(c.problem_owner.is_none());
    assert!(!c.confirmed("Orders") && !c.rejected("Orders"));
    assert!(
        c.bet_rejected(&bet),
        "a bet the file does not mention is left as it was"
    );
    assert!(
        c.answers.is_empty(),
        "the file is the owner's whole set of answers"
    );

    // a file that is too large or broken changes nothing
    fs::write(&other, vec![b' '; owner::MAX_BODY + 1]).unwrap();
    assert!(
        !plumb_bin(&[
            "apply-owner",
            out.to_str().unwrap(),
            "--owner",
            other.to_str().unwrap()
        ])
        .0
    );
    fs::write(&other, "{\"p\": 3}").unwrap();
    assert!(
        !plumb_bin(&[
            "apply-owner",
            out.to_str().unwrap(),
            "--owner",
            other.to_str().unwrap()
        ])
        .0
    );
    assert!(Corrections::load(&out).unwrap().bet_rejected(&bet));
    // correct bet on the command line
    let (ok, text) = plumb_bin(&["correct", out.to_str().unwrap(), "bet", &bet, "confirm"]);
    assert!(ok, "{text}");
    assert!(Corrections::load(&out).unwrap().bet_confirmed(&bet));
    assert!(!plumb_bin(&["correct", out.to_str().unwrap(), "bet", "B-nope", "confirm"]).0);
}
