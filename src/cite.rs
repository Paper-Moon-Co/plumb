//! A citation holds only if its quote is really on those lines of the snapshot.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::gather::{sha256, Manifest};
use crate::Result;

/// A cited range may be a little wider than the quote, but not a whole file.
const MAX_SPAN: usize = 20;
const MIN_QUOTE: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Citation {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub quote: String,
}

pub struct Snapshot {
    root: PathBuf,
    files: HashMap<String, String>,
}

impl Snapshot {
    pub fn new(out: &Path, manifest: &Manifest) -> Snapshot {
        Snapshot {
            root: out.join("snapshot"),
            files: manifest
                .files
                .iter()
                .map(|f| (f.path.clone(), f.sha256.clone()))
                .collect(),
        }
    }

    /// Only paths in the manifest can be read, so no path can lead elsewhere.
    pub fn read(&self, path: &str) -> Result<String> {
        let hash = self.files.get(path).ok_or("no such file in the snapshot")?;
        let full = self.root.join(path);
        let regular = full
            .symlink_metadata()
            .map(|m| m.is_file())
            .unwrap_or(false);
        if !regular {
            return Err("file is missing from the snapshot".into());
        }
        let text = std::fs::read_to_string(&full).map_err(|e| e.to_string())?;
        if sha256(text.as_bytes()) != *hash {
            return Err("file has changed since it was gathered".into());
        }
        Ok(text)
    }

    /// The citation narrowed to the lines the quote is on, or why it fails.
    pub fn check(&self, c: &Citation) -> Result<Citation> {
        let text = self.read(&c.path)?;
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        let count = lines.len() - usize::from(text.ends_with('\n') || text.is_empty());
        if c.start_line == 0 || c.end_line < c.start_line || c.end_line > count {
            return Err("line range is outside the file".into());
        }
        if c.end_line - c.start_line >= MAX_SPAN {
            return Err(format!("line range is over {MAX_SPAN} lines"));
        }
        let quote = c.quote.replace("\r\n", "\n");
        let quote = quote.trim_end_matches('\n');
        if quote.chars().filter(|c| !c.is_whitespace()).count() < MIN_QUOTE {
            return Err("quote is too short to show anything".into());
        }
        let range = lines[c.start_line - 1..c.end_line].join("\n");
        let at = range.find(quote).ok_or("quote is not on those lines")?;
        let start_line = c.start_line + range[..at].matches('\n').count();
        Ok(Citation {
            path: c.path.clone(),
            start_line,
            end_line: start_line + quote.matches('\n').count(),
            quote: quote.to_string(),
        })
    }
}
