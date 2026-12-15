//! Things that actually run, found in the exported (already masked) files.
//! This is computed from manifests and entry points, not guessed by a model.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Runnable {
    pub id: String,
    /// "command", "service", "scheduled job" or "job"
    pub kind: String,
    pub name: String,
    pub path: String,
    pub line: usize,
}

struct Found<'a> {
    path: &'a str,
    out: &'a mut Vec<Runnable>,
}

impl Found<'_> {
    fn add(&mut self, kind: &str, name: &str, line: usize) {
        self.out.push(Runnable {
            id: String::new(),
            kind: kind.into(),
            name: name
                .trim()
                .trim_matches(['"', '\''])
                .chars()
                .take(100)
                .collect(),
            path: self.path.into(),
            line,
        });
    }
}

pub fn is_test(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    path.split('/')
        .any(|c| matches!(c, "tests" | "test" | "fixtures" | "testdata"))
        || file.starts_with("test_")
        || file.ends_with("_test.py")
}

pub fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|l| l.contains(needle))
        .map_or(1, |i| i + 1)
}

/// `files` are (path, text, executable), in path order.
pub fn find<'a>(files: impl Iterator<Item = (&'a str, &'a str, bool)>) -> Vec<Runnable> {
    let mut out = Vec::new();
    for (path, text, executable) in files {
        if is_test(path) {
            continue;
        }
        let file = path.rsplit('/').next().unwrap_or(path);
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        let stem = file.split_once('.').map_or(file, |(s, _)| s);
        let mut f = Found {
            path,
            out: &mut out,
        };
        let before = f.out.len();
        match file {
            "pyproject.toml" => pyproject(&mut f, text),
            "Cargo.toml" => {
                if let Ok(t) = text.parse::<toml::Table>() {
                    for bin in t
                        .get("bin")
                        .and_then(|b| b.as_array())
                        .into_iter()
                        .flatten()
                    {
                        if let Some(name) = bin.get("name").and_then(|n| n.as_str()) {
                            f.add("command", name, line_of(text, &format!("\"{name}\"")));
                        }
                    }
                }
            }
            "package.json" => {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
                    for key in ["start", "serve", "dev"] {
                        if v["scripts"][key].is_string() {
                            f.add(
                                "command",
                                &format!("npm run {key}"),
                                line_of(text, &format!("\"{key}\"")),
                            );
                        }
                    }
                    for name in v["bin"].as_object().into_iter().flat_map(|b| b.keys()) {
                        f.add("command", name, line_of(text, &format!("\"{name}\"")));
                    }
                }
            }
            "Procfile" => {
                for (i, l) in text.lines().enumerate() {
                    if let Some((name, _)) = l.split_once(':').filter(|_| !l.starts_with('#')) {
                        f.add("service", name, i + 1);
                    }
                }
            }
            _ => {}
        }
        // Patches only change objects that are declared elsewhere.
        if file.ends_with(".json") && !file.starts_with("patch") {
            json_objects(&mut f, text);
        }
        if file.starts_with("Dockerfile") || file.ends_with(".Dockerfile") {
            for (i, l) in text.lines().enumerate() {
                if l.starts_with("ENTRYPOINT") || l.starts_with("CMD") {
                    f.add("service", &format!("container {path}: {l}"), i + 1);
                }
            }
        } else if file.ends_with(".yml") || file.ends_with(".yaml") {
            yaml(&mut f, file, text);
        } else if file.ends_with(".timer") {
            f.add("scheduled job", file, 1);
        } else if file.ends_with(".service") {
            f.add("service", file, line_of(text, "ExecStart"));
        } else if file.ends_with(".plist") && text.contains("<key>Label</key>") {
            let kind = if text.contains("StartInterval") || text.contains("StartCalendarInterval") {
                "scheduled job"
            } else {
                "service"
            };
            f.add(kind, file, line_of(text, "<key>Label</key>"));
        } else if file.ends_with(".py") {
            let main = text
                .lines()
                .position(|l| l.starts_with("if __name__") && l.contains("__main__"));
            if let Some(i) = main {
                let name = if stem == "__main__" { dir } else { path };
                f.add("command", name, i + 1);
            } else if file == "__main__.py" {
                f.add("command", dir, 1);
            }
        } else if file.ends_with(".rs") {
            let crate_bin = path.ends_with("src/main.rs") || path.contains("src/bin/");
            if crate_bin && text.contains("fn main(") {
                let name = if file == "main.rs" { dir } else { path };
                f.add("command", name, line_of(text, "fn main("));
            }
        }
        if f.out.len() == before && executable && text.starts_with("#!") {
            f.add("command", path, 1);
        }
    }
    // An object repeated across overlays is one thing.
    let mut objects = std::collections::HashSet::new();
    out.retain(|r| !is_object(&r.name) || objects.insert(r.name.clone()));
    for (i, r) in out.iter_mut().enumerate() {
        r.id = format!("R{}", i + 1);
    }
    out
}

fn pyproject(f: &mut Found, text: &str) {
    let Ok(t) = text.parse::<toml::Table>() else {
        return;
    };
    let tables = [
        t.get("project").and_then(|p| p.get("scripts")),
        t.get("tool")
            .and_then(|p| p.get("poetry"))
            .and_then(|p| p.get("scripts")),
    ];
    for name in tables
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_table())
        .flat_map(|s| s.keys())
    {
        f.add("command", name, line_of(text, name));
    }
}

const OBJECTS: [(&str, &str); 5] = [
    ("CronJob", "scheduled job"),
    ("Job", "job"),
    ("Deployment", "service"),
    ("StatefulSet", "service"),
    ("DaemonSet", "service"),
];

fn is_object(name: &str) -> bool {
    OBJECTS
        .iter()
        .any(|(k, _)| name.split_once(' ').is_some_and(|(first, _)| first == *k))
}

fn object(f: &mut Found, kind: &str, name: &str, line: usize) {
    if let Some((_, what)) = OBJECTS.iter().find(|(k, _)| *k == kind) {
        f.add(what, &format!("{kind} {name}"), line);
    }
}

/// Kubernetes objects written as JSON: one object, or a list of them.
fn json_objects(f: &mut Found, text: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    let items = v["items"].as_array().or_else(|| v.as_array());
    for o in items.map_or_else(|| vec![&v], |a| a.iter().collect()) {
        if let (Some(kind), Some(name), true) = (
            o["kind"].as_str(),
            o["metadata"]["name"].as_str(),
            o["apiVersion"].is_string(),
        ) {
            object(f, kind, name, line_of(text, &format!("\"{name}\"")));
        }
    }
}

/// Kubernetes objects, Compose services and CI workflows, read line by line.
fn yaml(f: &mut Found, file: &str, text: &str) {
    if f.path.contains(".github/workflows/") {
        let scheduled = text
            .lines()
            .any(|l| l.trim_start().starts_with("schedule:"));
        f.add(
            if scheduled { "scheduled job" } else { "job" },
            &format!("CI workflow {file}"),
            1,
        );
        return;
    }
    if file.contains("compose") {
        let mut in_services = false;
        let mut indent = 0;
        for (i, l) in text.lines().enumerate() {
            let body = l.trim_start();
            if body.is_empty() || body.starts_with('#') {
                continue;
            }
            let depth = l.len() - body.len();
            if depth == 0 {
                in_services = body.starts_with("services:");
                indent = 0;
            } else if in_services {
                if indent == 0 {
                    indent = depth;
                }
                if depth == indent {
                    f.add("service", body.trim_end_matches(':'), i + 1);
                }
            }
        }
        return;
    }
    // one entry per Kubernetes document
    let mut kind: Option<(&str, usize)> = None;
    let mut name = None;
    let mut in_metadata = false;
    let lines = text.lines().chain(std::iter::once("---"));
    for (i, l) in lines.enumerate() {
        if l.starts_with("---") {
            if let Some((k, line)) = kind.take() {
                object(f, k, name.unwrap_or("?"), line);
            }
            name = None;
            in_metadata = false;
        } else if let Some(k) = l.strip_prefix("kind:") {
            kind = Some((k.trim(), i + 1));
        } else if !l.starts_with(' ') {
            in_metadata = l.starts_with("metadata:");
        } else if in_metadata && name.is_none() {
            name = l.strip_prefix("  name:").map(str::trim);
        }
    }
}
