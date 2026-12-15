//! Step 1, no model: export a filtered, masked snapshot of one commit into
//! plumb's own folder, and describe it.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{self, Config};
use crate::guards::{self, Guard};
use crate::mask::{Counts, Masker};
use crate::runnables::{self, Runnable};
use crate::{git, outline, Result};

pub const MARKER: &str = ".plumb";
/// Where plumb puts what it computed inside the snapshot.
pub const HISTORY: &str = "_plumb/history.txt";
const MAX_FILE: u64 = 1_000_000;
const DOC_MENTIONS: usize = 5;

#[derive(Debug, Serialize, Deserialize)]
pub struct Exported {
    pub path: String,
    pub lines: usize,
    pub chars: usize,
    pub sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Excluded {
    pub path: String,
    pub reason: String,
}

/// Stays on this machine; never part of what a model sees.
#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub repo: String,
    pub commit: String,
    pub config: Option<String>,
    pub client_terms: Vec<String>,
    pub exclude_globs: Vec<String>,
    pub files: Vec<Exported>,
    pub excluded: Vec<Excluded>,
    pub masked: Counts,
    pub masked_by_file: BTreeMap<String, Counts>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Document {
    pub path: String,
    pub title: String,
    pub decision: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub commits: usize,
    pub shown: usize,
    pub omitted: usize,
    pub first: String,
    pub last: String,
    /// Newest first.
    pub subjects: Vec<String>,
}

/// Everything here is derived from masked content only.
#[derive(Debug, Serialize, Deserialize)]
pub struct Gathered {
    pub name: String,
    pub commit: String,
    pub documents: Vec<Document>,
    pub history: History,
    pub runnables: Vec<Runnable>,
    /// Rules and guards declared in manifests. Absent in older runs.
    #[serde(default)]
    pub guards: Vec<Guard>,
    pub outline: BTreeMap<String, Vec<String>>,
}

impl Gathered {
    /// Nothing gathered: for a result folder that has no `gather.json`.
    pub fn empty() -> Gathered {
        Gathered {
            name: String::new(),
            commit: String::new(),
            documents: vec![],
            history: History::default(),
            runnables: vec![],
            guards: vec![],
            outline: BTreeMap::new(),
        }
    }
}

pub struct Options {
    pub repo: PathBuf,
    pub out: Option<PathBuf>,
    pub rev: String,
    pub config: Config,
    pub config_path: Option<PathBuf>,
}

pub fn globs(patterns: &[String]) -> Result<Vec<(String, GlobSet)>> {
    patterns
        .iter()
        .map(|p| {
            let glob = GlobBuilder::new(p)
                .case_insensitive(true)
                .build()
                .map_err(|e| format!("bad exclude glob {p:?}: {e}"))?;
            let mut set = GlobSetBuilder::new();
            set.add(glob);
            Ok((p.clone(), set.build().map_err(|e| e.to_string())?))
        })
        .collect()
}

fn extension(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.')
        .map_or(String::new(), |(_, e)| e.to_ascii_lowercase())
}

fn is_document(path: &str) -> bool {
    matches!(
        extension(path).as_str(),
        "md" | "markdown"
            | "txt"
            | "rst"
            | "adoc"
            | "org"
            | "json"
            | "jsonl"
            | "yaml"
            | "yml"
            | "toml"
            | "csv"
            | "tsv"
            | "html"
    )
}

/// Files that are left out whatever the config says.
fn built_in_exclusion(path: &str) -> Option<&'static str> {
    let file = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let secret =
        (file.starts_with(".env") && !file.ends_with(".example") && !file.ends_with(".sample"))
            || file == ".local-secrets"
            || file.starts_with("id_rsa")
            || file.starts_with("id_ed25519")
            || matches!(extension(path).as_str(), "pem" | "key" | "p12" | "pfx");
    if secret {
        return Some("secret file");
    }
    if file.ends_with(".lock") || matches!(file.as_str(), "package-lock.json" | "pnpm-lock.yaml") {
        return Some("generated lock file");
    }
    None
}

fn safe(path: &str) -> bool {
    !path.contains(['\\', '\n', '\r', '\u{fffd}'])
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && !path.split('/').any(|c| c.eq_ignore_ascii_case(".git"))
}

pub fn sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Resolve as far as the path exists, so a symlink cannot hide where it leads.
fn real_path(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
    if absolute.components().any(|c| c == Component::ParentDir) {
        return Err(format!(
            "{}: '..' is not allowed in the output path",
            path.display()
        ));
    }
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    while existing.symlink_metadata().is_err() {
        rest.push(existing.file_name().ok_or("bad output path")?);
        existing = existing.parent().ok_or("bad output path")?;
    }
    let mut real = existing
        .canonicalize()
        .map_err(|e| format!("{}: {e}", existing.display()))?;
    real.extend(rest.iter().rev());
    Ok(real)
}

/// Case is ignored: the usual macOS file system does.
fn within(path: &Path, root: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(root))
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Returns the folder written.
pub fn gather(opts: &Options) -> Result<(PathBuf, Manifest, Gathered)> {
    let repo = opts
        .repo
        .canonicalize()
        .map_err(|e| format!("{}: {e}", opts.repo.display()))?;
    let commit = git::resolve(&repo, &opts.rev)?;
    let roots = git::roots(&repo)?;
    let masker = Masker::new(&opts.config.client_terms)?;
    let globs = globs(&opts.config.exclude)?;

    // The top of the repository, so a sub folder gives the same answer.
    let top = roots.get(1).cloned().unwrap_or_else(|| repo.clone());
    let base = top
        .file_name()
        .map_or_else(|| "repo".into(), |n| n.to_string_lossy().into_owned());
    let name = masker.mask(&base).0;
    let out = match &opts.out {
        Some(o) => o.clone(),
        None => {
            let slug: String = base
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let id = &sha256(top.to_string_lossy().as_bytes())[..8];
            let slug = if masker.names_client(&base) {
                "repo".into()
            } else {
                slug
            };
            config::data_dir()?.join(format!("{slug}-{id}"))
        }
    };
    let out = real_path(&out)?;
    for root in &roots {
        if within(&out, root) || within(root, &out) {
            return Err(format!(
                "the output folder {} overlaps the repository {}; nothing is ever written there",
                out.display(),
                root.display()
            ));
        }
    }

    // Decide what to export, from paths and tree entries first.
    let mut excluded = Vec::new();
    let mut wanted = Vec::new();
    let mut seen = HashSet::new();
    for entry in git::tree(&repo, &commit)? {
        let path = &entry.path;
        let reason = if entry.mode == "120000" {
            Some("symbolic link".into())
        } else if entry.mode == "160000" {
            Some("submodule".into())
        } else if !safe(path) || path.split('/').next() == Some("_plumb") {
            Some("unsafe or reserved path".into())
        } else if let Some((glob, _)) = globs.iter().find(|(_, set)| set.is_match(path)) {
            Some(format!("matches excluded glob `{glob}`"))
        } else if let Some(reason) = built_in_exclusion(path) {
            Some(reason.into())
        } else if masker.names_client(path) {
            Some("path names a client".into())
        } else if entry.size > MAX_FILE {
            Some("larger than 1 MB".into())
        } else if !seen.insert(path.to_lowercase()) {
            Some("path differs from another only by case".into())
        } else {
            None
        };
        match reason {
            Some(reason) => excluded.push(Excluded {
                path: entry.path,
                reason,
            }),
            None => wanted.push(entry),
        }
    }

    // Read the rest, then filter on content.
    let mut masked = Counts::default();
    let mut masked_by_file = BTreeMap::new();
    let mut texts: Vec<(String, String, bool)> = Vec::new();
    let oids: Vec<&str> = wanted.iter().map(|e| e.oid.as_str()).collect();
    git::blobs(&repo, &oids, |i, data| {
        let entry = &wanted[i];
        let path = entry.path.clone();
        let text = match String::from_utf8(data) {
            Ok(t) if !t.contains('\0') => t,
            _ => {
                excluded.push(Excluded {
                    path,
                    reason: "not a text file".into(),
                });
                return Ok(());
            }
        };
        if is_document(&path) {
            let n = masker.client_lines(&text);
            if n >= DOC_MENTIONS {
                let reason = format!("document with {n} lines naming a client");
                excluded.push(Excluded { path, reason });
                return Ok(());
            }
        }
        let (text, counts) = masker.mask(&text);
        if counts.total() > 0 {
            masked.add(counts);
            masked_by_file.insert(path.clone(), counts);
        }
        texts.push((path, text, entry.mode == "100755"));
        Ok(())
    })?;
    excluded.sort_by(|a, b| a.path.cmp(&b.path));

    // History: leave out commits that are about excluded material.
    let exported: HashSet<&str> = texts.iter().map(|(p, _, _)| p.as_str()).collect();
    let dropped: HashSet<&str> = excluded.iter().map(|e| e.path.as_str()).collect();
    let hidden = |p: &str| {
        !exported.contains(p)
            && (dropped.contains(p)
                || masker.names_client(p)
                || globs.iter().any(|(_, set)| set.is_match(p)))
    };
    let commits = git::log(&repo, &commit)?;
    let mut history = History {
        commits: commits.len(),
        first: commits.last().map(|c| c.date.clone()).unwrap_or_default(),
        last: commits.first().map(|c| c.date.clone()).unwrap_or_default(),
        ..History::default()
    };
    let mut log_text = String::from("Commit messages, newest first. Written by plumb from git.\n");
    for c in &commits {
        let about_client = masker.names_client(&c.message);
        let all_hidden = !c.paths.is_empty() && c.paths.iter().all(|p| hidden(p));
        let mixed = about_client && c.paths.iter().any(|p| hidden(p));
        if all_hidden || mixed || masker.client_lines(&c.message) >= DOC_MENTIONS {
            history.omitted += 1;
            continue;
        }
        let (message, counts) = masker.mask(&c.message);
        masked.add(counts);
        history.shown += 1;
        history.subjects.push(format!(
            "{} {}",
            c.date,
            message.lines().next().unwrap_or("")
        ));
        log_text.push_str(&format!("\n== {}\n{message}\n", c.date));
    }
    texts.push((HISTORY.into(), log_text, false));

    let documents = texts
        .iter()
        .filter(|(p, _, _)| {
            matches!(
                extension(p).as_str(),
                "md" | "markdown" | "rst" | "adoc" | "txt"
            )
        })
        .filter(|(p, _, _)| p != HISTORY)
        .map(|(path, text, _)| {
            let title = text
                .lines()
                .find(|l| l.starts_with('#'))
                .map(|l| l.trim_start_matches('#').trim().chars().take(100).collect())
                .unwrap_or_default();
            let lower = path.to_lowercase();
            let decision =
                lower.contains("decision") || lower.split('/').any(|c| c == "adr" || c == "adrs");
            Document {
                path: path.clone(),
                title,
                decision,
            }
        })
        .collect();
    let gathered = Gathered {
        name,
        commit: commit.clone(),
        documents,
        history,
        runnables: runnables::find(texts.iter().map(|(p, t, x)| (p.as_str(), t.as_str(), *x))),
        guards: guards::find(texts.iter().map(|(p, t, _)| (p.as_str(), t.as_str()))),
        outline: texts
            .iter()
            .filter_map(|(p, t, _)| outline::outline(p, t).map(|o| (p.clone(), o)))
            .filter(|(_, o)| !o.is_empty())
            .collect(),
    };

    // Last line of defence: nothing that leaves may still name a client.
    let summary = serde_json::to_string(&gathered).map_err(|e| e.to_string())?;
    if masker.names_client(&summary) {
        return Err("a client term survived masking in the summary; nothing was written".into());
    }
    if let Some((path, _, _)) = texts
        .iter()
        .find(|(p, t, _)| masker.names_client(p) || masker.names_client(t))
    {
        return Err(format!(
            "a client term survived masking in {path}; nothing was written"
        ));
    }

    prepare(&out)?;
    let snapshot = out.join("snapshot");
    let mut files = Vec::new();
    for (path, text, _) in &texts {
        let target = snapshot.join(path);
        let parent = target.parent().ok_or("bad path")?;
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        fs::write(&target, text).map_err(|e| format!("{}: {e}", target.display()))?;
        files.push(Exported {
            path: path.clone(),
            lines: text.lines().count(),
            chars: text.chars().count(),
            sha256: sha256(text.as_bytes()),
        });
    }
    let manifest = Manifest {
        repo: top.to_string_lossy().into_owned(),
        commit,
        config: opts
            .config_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        client_terms: opts.config.client_terms.clone(),
        exclude_globs: opts.config.exclude.clone(),
        files,
        excluded,
        masked,
        masked_by_file,
    };
    write_json(&out.join("manifest.json"), &manifest)?;
    write_json(&out.join("gather.json"), &gathered)?;
    Ok((out, manifest, gathered))
}

/// Refuse to reuse a folder plumb did not make, then clear the old snapshot.
fn prepare(out: &Path) -> Result<()> {
    let fail = |e: std::io::Error| format!("{}: {e}", out.display());
    fs::create_dir_all(out).map_err(fail)?;
    if !out.join(MARKER).exists() {
        if fs::read_dir(out).map_err(fail)?.next().is_some() {
            return Err(format!(
                "{} is not empty and plumb did not make it; choose another folder",
                out.display()
            ));
        }
        fs::write(out.join(MARKER), "made by plumb\n").map_err(fail)?;
    }
    let snapshot = out.join("snapshot");
    match snapshot.symlink_metadata() {
        Ok(m) if m.is_dir() => fs::remove_dir_all(&snapshot).map_err(fail),
        Ok(_) => fs::remove_file(&snapshot).map_err(fail),
        Err(_) => Ok(()),
    }
}
