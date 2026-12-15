#![allow(dead_code)]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use plumb::config::Config;
use plumb::gather::{self, Gathered, Manifest, Options};
use plumb::model::{Model, Request, Response};
use serde_json::{json, Value};
use tempfile::TempDir;

pub fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn put(repo: &Path, path: &str, text: &str) {
    let full = repo.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

pub fn commit(repo: &Path, message: &str) {
    git(repo, &["add", "-A", "-f"]);
    git(repo, &["commit", "-q", "-m", message]);
}

/// A temporary folder holding `repo` and room for plumb's output.
pub fn repo(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("shop");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    for (path, text) in files {
        put(&repo, path, text);
    }
    commit(&repo, "first commit");
    (tmp, repo)
}

pub fn config() -> Config {
    Config {
        exclude: vec!["tenants/**".into(), "**/.env*".into()],
        client_terms: ["Acme Corp", "Globex", "quux", "QUUX-"]
            .map(String::from)
            .to_vec(),
    }
}

pub fn gather_into(
    repo: &Path,
    out: &Path,
    config: Config,
) -> plumb::Result<(PathBuf, Manifest, Gathered)> {
    gather::gather(&Options {
        repo: repo.into(),
        out: Some(out.into()),
        rev: "HEAD".into(),
        config,
        config_path: None,
    })
}

type Answer = Box<dyn Fn(&str, &str) -> Value + Send + Sync>;

/// Never calls anything: records what it was asked and answers as told.
pub struct Fake {
    pub answer: Answer,
    pub cost: f64,
    pub seen: Mutex<Vec<(String, String, PathBuf, f64)>>,
}

impl Fake {
    pub fn new(answer: Value) -> Fake {
        Fake::by(move |_, _| answer.clone())
    }

    /// Answers with what `f` makes of (system, prompt).
    pub fn by(f: impl Fn(&str, &str) -> Value + Send + Sync + 'static) -> Fake {
        Fake {
            answer: Box::new(f),
            cost: 0.5,
            seen: Mutex::default(),
        }
    }
}

impl Model for Fake {
    fn name(&self) -> String {
        "fake".into()
    }
    fn ask(&self, r: &Request) -> plumb::Result<Response> {
        self.seen.lock().unwrap().push((
            r.system.into(),
            r.prompt.into(),
            r.workdir.into(),
            r.max_usd,
        ));
        Ok(Response {
            output: (self.answer)(r.system, r.prompt),
            cost_usd: Some(self.cost),
        })
    }
}

pub fn cited(text: &str, path: &str, line: usize, quote: &str) -> Value {
    json!({"status": "inferred", "text": text,
           "citations": [{"path": path, "start_line": line, "end_line": line, "quote": quote}]})
}

pub fn unknown(text: &str) -> Value {
    json!({"status": "unknown", "text": text, "citations": []})
}

pub fn stated(text: &str, path: &str, line: usize, quote: &str) -> Value {
    json!({"status": "stated", "text": text,
           "citations": [{"path": path, "start_line": line, "end_line": line, "quote": quote}]})
}

pub fn inferred_empty(text: &str) -> Value {
    json!({"status": "inferred", "text": text, "citations": []})
}
