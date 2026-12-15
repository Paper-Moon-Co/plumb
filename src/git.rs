//! Read-only access to one commit. Only object-reading commands are used, with
//! the settings that could make git run a program or write turned off.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::Result;

pub struct Entry {
    pub mode: String,
    pub oid: String,
    pub size: u64,
    pub path: String,
}

pub struct Commit {
    pub id: String,
    pub date: String,
    pub message: String,
    pub paths: Vec<String>,
}

fn command(repo: &Path) -> Command {
    let mut c = Command::new("git");
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_COMMON_DIR",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        c.env_remove(var);
    }
    c.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args([
            "-c",
            "log.showSignature=false",
            "-c",
            "core.quotePath=false",
        ]);
    c
}

fn run(repo: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = command(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn line(repo: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&run(repo, args)?)
        .trim_end()
        .to_string())
}

pub fn resolve(repo: &Path, rev: &str) -> Result<String> {
    let spec = format!("{rev}^{{commit}}");
    line(repo, &["rev-parse", "--verify", "--end-of-options", &spec])
}

/// Folders that belong to the repository: nothing may be written under them.
pub fn roots(repo: &Path) -> Result<Vec<PathBuf>> {
    let mut roots = vec![repo.to_path_buf()];
    for arg in ["--show-toplevel", "--absolute-git-dir", "--git-common-dir"] {
        if let Ok(dir) = line(repo, &["rev-parse", arg]) {
            let dir = PathBuf::from(dir);
            roots.push(if dir.is_absolute() {
                dir
            } else {
                repo.join(dir)
            });
        }
    }
    roots
        .iter()
        .map(|r| {
            r.canonicalize()
                .map_err(|e| format!("{}: {e}", r.display()))
        })
        .collect()
}

pub fn tree(repo: &Path, commit: &str) -> Result<Vec<Entry>> {
    let out = run(repo, &["ls-tree", "-r", "-z", "-l", "--full-tree", commit])?;
    let mut entries = Vec::new();
    for record in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let tab = record
            .iter()
            .position(|b| *b == b'\t')
            .ok_or("unexpected ls-tree output")?;
        let meta = String::from_utf8_lossy(&record[..tab]);
        let mut fields = meta.split_whitespace();
        let (Some(mode), Some(_), Some(oid), Some(size)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("unexpected ls-tree output".into());
        };
        entries.push(Entry {
            mode: mode.into(),
            oid: oid.into(),
            size: size.parse().unwrap_or(0),
            path: String::from_utf8_lossy(&record[tab + 1..]).into_owned(),
        });
    }
    Ok(entries)
}

/// Raw bytes of each object, in order. No filters or text conversion apply.
pub fn blobs(
    repo: &Path,
    oids: &[&str],
    mut each: impl FnMut(usize, Vec<u8>) -> Result<()>,
) -> Result<()> {
    let mut child = command(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
    for (i, oid) in oids.iter().enumerate() {
        // One request at a time, so neither pipe can fill up.
        writeln!(stdin, "{oid}")
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("git cat-file: {e}"))?;
        let mut header = String::new();
        stdout
            .read_line(&mut header)
            .map_err(|e| format!("git cat-file: {e}"))?;
        let size: usize = header
            .split_whitespace()
            .nth(2)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("git cat-file could not read {oid}"))?;
        let mut data = vec![0; size + 1];
        stdout
            .read_exact(&mut data)
            .map_err(|e| format!("git cat-file: {e}"))?;
        data.pop();
        each(i, data)?;
    }
    drop(stdin);
    child.wait().map_err(|e| format!("git cat-file: {e}"))?;
    Ok(())
}

/// History of `commit`, newest first. Authors are deliberately not read.
pub fn log(repo: &Path, commit: &str) -> Result<Vec<Commit>> {
    let out = run(
        repo,
        &[
            "log",
            "--no-show-signature",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--diff-merges=first-parent",
            "--name-only",
            "--date=short",
            "--format=%x1e%h%x1f%ad%x1f%B%x1f",
            commit,
            "--",
        ],
    )?;
    Ok(String::from_utf8_lossy(&out)
        .split('\x1e')
        .filter_map(|record| {
            let (id, rest) = record.split_once('\x1f')?;
            let (date, rest) = rest.split_once('\x1f')?;
            let (message, paths) = rest.rsplit_once('\x1f')?;
            Some(Commit {
                id: id.trim().into(),
                date: date.into(),
                message: message.trim().into(),
                paths: paths
                    .lines()
                    .filter(|p| !p.is_empty())
                    .map(String::from)
                    .collect(),
            })
        })
        .collect())
}
