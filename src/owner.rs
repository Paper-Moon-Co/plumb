//! What the owner types into the viewer: the problem P, answers to questions,
//! and marks on parts and bets. One small validated JSON object, saved next to
//! the graph file, and later copied into `corrections.json` by
//! `plumb apply-owner`. Nothing here reads or writes any other place.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::corrections::{self, BetCorrection, Corrections, PartCorrection};
use crate::gather::read_json;
use crate::propose::Built;
use crate::{decisions, Result};

/// The most a write may carry, in bytes.
pub const MAX_BODY: usize = 64 * 1024;
pub const MAX_P: usize = 8_000;
pub const MAX_TEXT: usize = 4_000;
pub const MAX_ID: usize = 160;
pub const MAX_ENTRIES: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Owner {
    pub v: u32,
    /// The system's problem, in the owner's words. Empty means not written.
    pub p: String,
    /// Answers to questions, by question id.
    pub answers: BTreeMap<String, String>,
    /// "confirm", "reject" or "" (clear), by `part:<key>` or `bet:<id>`.
    pub marks: BTreeMap<String, String>,
    /// The owner's own wording for a part or a bet, by the same ids.
    pub edits: BTreeMap<String, String>,
}

/// Text with control characters removed. Newlines and tabs are kept in free
/// text, and become spaces elsewhere.
fn clean(text: &str, keep_lines: bool) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\t' if keep_lines => Some(c),
            '\r' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

fn clean_id(id: &str) -> Result<String> {
    let id = clean(id, false);
    let id = id.trim();
    if id.is_empty() || id.chars().count() > MAX_ID {
        return Err("an id is empty or too long".into());
    }
    Ok(id.to_string())
}

fn text_map(v: Option<&Value>, what: &str, max: usize) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let Some(v) = v else { return Ok(out) };
    let o = v
        .as_object()
        .ok_or_else(|| format!("{what} must be an object"))?;
    if o.len() > MAX_ENTRIES {
        return Err(format!("{what} has too many entries"));
    }
    for (k, v) in o {
        let s = v
            .as_str()
            .ok_or_else(|| format!("{what} values must be text"))?;
        let s = clean(s, true);
        if s.chars().count() > max {
            return Err(format!("a value in {what} is too long"));
        }
        if !s.trim().is_empty() {
            out.insert(clean_id(k)?, s.trim().to_string());
        }
    }
    Ok(out)
}

impl Owner {
    /// Check a body of unknown shape, strip control characters and limit
    /// lengths. Anything unexpected is refused, not repaired.
    pub fn validate(v: &Value) -> Result<Owner> {
        let o = v.as_object().ok_or("the body must be a JSON object")?;
        for k in o.keys() {
            if !["v", "p", "answers", "marks", "edits"].contains(&k.as_str()) {
                return Err(format!("unknown field {k:?}"));
            }
        }
        if let Some(n) = o.get("v") {
            if n.as_u64() != Some(1) {
                return Err("v must be 1".into());
            }
        }
        let p = match o.get("p") {
            None => String::new(),
            Some(Value::String(s)) => clean(s, true),
            Some(_) => return Err("p must be text".into()),
        };
        if p.chars().count() > MAX_P {
            return Err("p is too long".into());
        }
        let mut marks = BTreeMap::new();
        if let Some(m) = o.get("marks") {
            let m = m.as_object().ok_or("marks must be an object")?;
            if m.len() > MAX_ENTRIES {
                return Err("marks has too many entries".into());
            }
            for (k, v) in m {
                let word = v.as_str().ok_or("a mark must be text")?;
                match word {
                    "confirm" | "reject" => {
                        marks.insert(clean_id(k)?, word.to_string());
                    }
                    // kept: it clears an earlier mark when applied
                    "" => {
                        marks.insert(clean_id(k)?, String::new());
                    }
                    _ => return Err("a mark must be confirm, reject or empty".into()),
                }
            }
        }
        Ok(Owner {
            v: 1,
            p: p.trim().to_string(),
            answers: text_map(o.get("answers"), "answers", MAX_TEXT)?,
            marks,
            edits: text_map(o.get("edits"), "edits", MAX_TEXT)?,
        })
    }

    pub fn parse(bytes: &[u8]) -> Result<Owner> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        Owner::validate(&v)
    }

    pub fn empty() -> Owner {
        Owner {
            v: 1,
            ..Owner::default()
        }
    }
}

/// Write `bytes` to `path` with mode 0600, by writing a sibling file and
/// renaming it over `path`, so a reader never sees half a file.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let name = path.file_name().ok_or("no file name")?.to_string_lossy();
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = path.with_file_name(format!(".{name}.tmp{}-{n}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

/// Where the owner's file for a graph file lives: `<graph-file>.owner.json`.
pub fn path_for(graph: &Path) -> PathBuf {
    let mut name = graph.as_os_str().to_os_string();
    name.push(".owner.json");
    PathBuf::from(name)
}

/// What `apply` did, for the command to print.
#[derive(Debug, Default)]
pub struct Applied {
    pub problem: &'static str,
    pub parts: usize,
    pub bets: usize,
    pub answers: usize,
    pub skipped: Vec<String>,
}

/// Copy the owner's P, marks, edits and answers into `corrections.json`.
/// The owner's file is the owner's whole state: a mark left out is cleared.
pub fn apply(dir: &Path, owner: &Owner) -> Result<Applied> {
    let built: Built = read_json(&dir.join("build.json"))?;
    let bets: Vec<String> = decisions::load(dir)
        .map(|d| d.decisions.iter().map(|d| d.id.clone()).collect())
        .unwrap_or_default();
    let mut all = Corrections::load(dir)?;
    let mut done = Applied {
        problem: match (owner.p.is_empty(), all.problem_owner.is_some()) {
            (true, true) => "cleared",
            (true, false) => "none written",
            (false, _) => "set",
        },
        ..Applied::default()
    };
    all.problem_owner = Some(owner.p.clone()).filter(|p| !p.is_empty());

    for p in &built.parts {
        let k = corrections::key(&p.name);
        let id = format!("part:{k}");
        let (mark, edit) = (owner.marks.get(&id), owner.edits.get(&id));
        if mark.is_none() && edit.is_none() {
            continue;
        }
        let entry = all.parts.entry(k).or_insert_with(|| PartCorrection {
            name: p.name.clone(),
            ..PartCorrection::default()
        });
        if let Some(m) = mark {
            entry.confirmed = m == "confirm";
            entry.rejected = m == "reject";
        }
        if let Some(e) = edit {
            entry.edited = Some(e.clone());
        }
        done.parts += 1;
    }
    for id in &bets {
        let key = format!("bet:{id}");
        let (mark, edit) = (owner.marks.get(&key), owner.edits.get(&key));
        if mark.is_none() && edit.is_none() {
            continue;
        }
        let entry = all.bets.entry(id.clone()).or_insert_with(|| BetCorrection {
            id: id.clone(),
            ..BetCorrection::default()
        });
        if let Some(m) = mark {
            entry.confirmed = m == "confirm";
            entry.rejected = m == "reject";
        }
        if let Some(e) = edit {
            entry.edited = Some(e.clone());
        }
        done.bets += 1;
    }
    let known_part = |id: &str| {
        built
            .parts
            .iter()
            .any(|p| format!("part:{}", corrections::key(&p.name)) == id)
    };
    for id in owner.marks.keys().chain(owner.edits.keys()) {
        let known = known_part(id)
            || id
                .strip_prefix("bet:")
                .is_some_and(|b| bets.iter().any(|x| x == b));
        if !known && !done.skipped.contains(id) {
            done.skipped.push(id.clone());
        }
    }
    all.answers = owner.answers.clone();
    done.answers = owner.answers.len();
    all.save(dir)?;
    Ok(done)
}

/// Ids the viewer can use for the questions of a result: used by tests and by
/// `apply` to say which answers match nothing.
pub fn question_id(text: &str) -> String {
    format!(
        "q:{}",
        &crate::gather::sha256(corrections::key(text).as_bytes())[..8]
    )
}
