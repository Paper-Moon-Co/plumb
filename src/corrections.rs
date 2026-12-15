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

/// The owner's judgement of one decision or bet, by its id.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BetCorrection {
    pub id: String,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub rejected: bool,
    #[serde(default)]
    pub edited: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Corrections {
    pub parts: BTreeMap<String, PartCorrection>,
    #[serde(default)]
    pub bets: BTreeMap<String, BetCorrection>,
    /// The problem, in the owner's own words. First-class: shown as "stated by
    /// the owner", used by later runs, reports and exports.
    #[serde(default)]
    pub problem_owner: Option<String>,
    /// The owner's answers to questions, by question id.
    #[serde(default)]
    pub answers: BTreeMap<String, String>,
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

    pub fn bet(&self, id: &str) -> Option<&BetCorrection> {
        self.bets.get(id)
    }

    pub fn bet_confirmed(&self, id: &str) -> bool {
        self.bet(id).is_some_and(|c| c.confirmed)
    }

    pub fn bet_rejected(&self, id: &str) -> bool {
        self.bet(id).is_some_and(|c| c.rejected)
    }

    /// The owner's problem as authoritative prompt text, or nothing.
    pub fn owner_problem_block(&self) -> String {
        match self.problem_owner.as_deref().map(str::trim) {
            Some(p) if !p.is_empty() => format!(
                "\n## The problem, as written by the owner (authoritative; provided by the owner, not read from the repository)\n{}\n",
                p.split_whitespace().collect::<Vec<_>>().join(" ")
            ),
            _ => String::new(),
        }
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

/// Record the owner's judgement of a bet. `known` are the ids in the current
/// decisions; an id that matches none of them is refused.
pub fn correct_bet(dir: &Path, id: &str, action: Action, known: &[String]) -> Result<()> {
    let id = known
        .iter()
        .find(|k| k.eq_ignore_ascii_case(id))
        .ok_or_else(|| format!("no bet with id {id:?}; ids are: {}", known.join(" ")))?
        .clone();
    let mut all = Corrections::load(dir)?;
    let entry = all.bets.entry(id.clone()).or_insert_with(|| BetCorrection {
        id,
        ..BetCorrection::default()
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
