//! The owner's corrections, kept by stable part name in `corrections.json` and
//! read again by every later run.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::gather::{read_json, write_json};
use crate::Result;

const FILE: &str = "corrections.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PartCorrection {
    pub name: String,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub rejected: bool,
    /// The owner's own wording; shown next to the model's, never merged into it.
    #[serde(default)]
    pub edited: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Corrections {
    pub parts: BTreeMap<String, PartCorrection>,
}

/// The stable key of a part: its name, lower case, spaces collapsed.
pub fn key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Corrections {
    pub fn load(dir: &Path) -> Result<Corrections> {
        let path = dir.join(FILE);
        if path.exists() {
            read_json(&path)
        } else {
            Ok(Corrections::default())
        }
    }

    pub fn part(&self, name: &str) -> Option<&PartCorrection> {
        self.parts.get(&key(name))
    }

    pub fn confirmed(&self, name: &str) -> bool {
        self.part(name).is_some_and(|c| c.confirmed)
    }

    pub fn rejected(&self, name: &str) -> bool {
        self.part(name).is_some_and(|c| c.rejected)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        write_json(&dir.join(FILE), self)
    }
}

pub enum Action {
    Confirm,
    Reject,
    Edit(String),
}

/// Record a correction. `known` are the part names in the current build; a
/// name that matches none of them is refused.
pub fn correct(dir: &Path, name: &str, action: Action, known: &[String]) -> Result<()> {
    let name = known
        .iter()
        .find(|k| key(k) == key(name))
        .ok_or_else(|| format!("no part named {name:?}; parts are: {}", known.join("; ")))?
        .clone();
    let mut all = Corrections::load(dir)?;
    let entry = all
        .parts
        .entry(key(&name))
        .or_insert_with(|| PartCorrection {
            name: name.clone(),
            ..PartCorrection::default()
        });
    match action {
        Action::Confirm => {
            entry.confirmed = true;
            entry.rejected = false;
        }
        Action::Reject => {
            entry.rejected = true;
            entry.confirmed = false;
        }
        Action::Edit(text) => entry.edited = Some(text),
    }
    all.save(dir)
}
