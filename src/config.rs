//! Exclusions and client terms. The file lives in plumb's own folder, never in
//! the repository being read.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::Result;

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Path globs to leave out. `*` also matches `/`. Case does not matter.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Names that must not reach the model. Case does not matter. Terms of four
    /// or fewer letters and digits only match as whole words.
    #[serde(default)]
    pub client_terms: Vec<String>,
}

/// plumb's own folder.
pub fn data_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join(".local/share/plumb"))
}

/// Load `explicit`, or `config.toml` in plumb's folder. A missing default file
/// gives an empty config; a missing explicit file is an error.
pub fn load(explicit: Option<&Path>) -> Result<(Config, Option<PathBuf>)> {
    let path = match explicit {
        Some(p) => p.to_path_buf(),
        None => {
            let p = data_dir()?.join("config.toml");
            match p.try_exists() {
                Ok(false) => return Ok((Config::default(), None)),
                _ => p,
            }
        }
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
    let config =
        toml::from_str(&text).map_err(|e| format!("bad config {}: {e}", path.display()))?;
    Ok((config, Some(path)))
}
