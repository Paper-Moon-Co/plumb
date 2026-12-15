//! Masking of client terms, email addresses and likely secrets. A replacement
//! never adds or removes a line, so line numbers stay true.

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

use crate::Result;

pub const CLIENT: &str = "[masked-client]";
pub const EMAIL: &str = "[masked-email]";
pub const SECRET: &str = "[masked-secret]";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub client: usize,
    pub email: usize,
    pub secret: usize,
}

impl Counts {
    pub fn add(&mut self, other: Counts) {
        self.client += other.client;
        self.email += other.email;
        self.secret += other.secret;
    }
    pub fn total(&self) -> usize {
        self.client + self.email + self.secret
    }
}

struct Term {
    re: Regex,
    bound_start: bool,
    bound_end: bool,
}

pub struct Masker {
    terms: Vec<Term>,
    whole_secrets: Vec<Regex>,
    value_secrets: Vec<Regex>,
    email: Regex,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("built-in pattern")
}

impl Masker {
    pub fn new(client_terms: &[String]) -> Result<Masker> {
        let mut terms = Vec::new();
        for term in client_terms {
            let words: Vec<String> = term.split_whitespace().map(regex::escape).collect();
            if words.is_empty() {
                continue;
            }
            // Words of a term may be joined, hyphenated, underscored or wrapped
            // onto the next line of a comment or paragraph.
            let gap = r"[ \t_.\-]*(?:\r?\n[ \t#/*>\-]*)?";
            let pattern = format!("(?i){}", words.join(gap));
            let re = Regex::new(&pattern).map_err(|e| format!("bad client term {term:?}: {e}"))?;
            let short = term.chars().filter(|c| c.is_alphanumeric()).count() <= 4;
            let alnum = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            terms.push(Term {
                re,
                bound_start: short && alnum(term.trim().chars().next()),
                bound_end: short && alnum(term.trim().chars().last()),
            });
        }
        Ok(Masker {
            terms,
            whole_secrets: vec![
                re(
                    r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
                ),
                re(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
                re(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b"),
                re(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b"),
                re(r"\bxox[abposr]-[A-Za-z0-9-]{10,}"),
                re(r"\bsk-[A-Za-z0-9_\-]{20,}"),
                re(r"\bAIza[0-9A-Za-z_\-]{30,}"),
                re(r"\bATATT[A-Za-z0-9_\-=]{20,}"),
                re(r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}"),
            ],
            // Group 1 is the secret part; the rest is kept.
            value_secrets: vec![
                // a quoted value assigned to a secret-sounding name
                re(
                    r#"(?i)(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key)[A-Za-z0-9_]*["']?\s*[:=]\s*["']([^"'\s$<{\[][^"'\s]{7,})["']"#,
                ),
                // NAME=value in env and shell files
                re(
                    r"(?m)^\s*(?:export\s+)?[A-Z0-9_]*(?:PASSWORD|SECRET|TOKEN|KEY)[A-Z0-9_]*=([A-Za-z0-9+/_\-]{16,})",
                ),
                re(r"(?i)\bbearer\s+([A-Za-z0-9._\-]{20,})"),
                // user:password@host in a URL
                re(r"://[^/\s:@'\x22]+:([^/\s@'\x22$<{]{3,})@"),
            ],
            email: re(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}"),
        })
    }

    /// Byte ranges naming a client, sorted and merged.
    pub fn client_spans(&self, text: &str) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        for term in &self.terms {
            let mut at = 0;
            while at <= text.len() {
                let Some(m) = term.re.find_at(text, at) else {
                    break;
                };
                let before = text[..m.start()].chars().next_back();
                let after = text[m.end()..].chars().next();
                // A short term also covers its plural: "QUUXs".
                let mut end = m.end();
                if term.bound_end && matches!(after, Some('s' | 'S')) {
                    end += 1;
                }
                let joined = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
                let cut_off = (term.bound_start && joined(before))
                    || (term.bound_end && joined(text[end..].chars().next()));
                if !cut_off && end > m.start() {
                    spans.push((m.start(), end));
                    at = end;
                } else {
                    at = m.start() + text[m.start()..].chars().next().map_or(1, char::len_utf8);
                }
            }
        }
        spans.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (s, e) in spans {
            match merged.last_mut() {
                Some(last) if s <= last.1 => last.1 = last.1.max(e),
                _ => merged.push((s, e)),
            }
        }
        merged
    }

    pub fn names_client(&self, text: &str) -> bool {
        !self.client_spans(text).is_empty()
    }

    /// How many lines mention a client.
    pub fn client_lines(&self, text: &str) -> usize {
        let mut lines = std::collections::BTreeSet::new();
        let (mut line, mut seen) = (0, 0);
        for (start, _) in self.client_spans(text) {
            line += text[seen..start].matches('\n').count();
            seen = start;
            lines.insert(line);
        }
        lines.len()
    }

    pub fn mask(&self, text: &str) -> (String, Counts) {
        let mut counts = Counts::default();
        let mut out = text.to_string();
        for re in &self.whole_secrets {
            out = re
                .replace_all(&out, |c: &Captures| {
                    counts.secret += 1;
                    format!("{SECRET}{}", "\n".repeat(c[0].matches('\n').count()))
                })
                .into_owned();
        }
        for re in &self.value_secrets {
            out = re
                .replace_all(&out, |c: &Captures| {
                    let whole = c.get(0).expect("match");
                    let value = c.get(1).expect("group");
                    if value.as_str().contains("[masked-") {
                        return whole.as_str().to_string();
                    }
                    counts.secret += 1;
                    format!(
                        "{}{SECRET}{}",
                        &whole.as_str()[..value.start() - whole.start()],
                        &whole.as_str()[value.end() - whole.start()..]
                    )
                })
                .into_owned();
        }
        out = self
            .email
            .replace_all(&out, |c: &Captures| {
                // systemd template units look like addresses
                if [".service", ".timer", ".socket"]
                    .iter()
                    .any(|s| c[0].ends_with(s))
                {
                    return c[0].to_string();
                }
                counts.email += 1;
                EMAIL.to_string()
            })
            .into_owned();
        let spans = self.client_spans(&out);
        if !spans.is_empty() {
            let mut masked = String::with_capacity(out.len());
            let mut last = 0;
            for (s, e) in spans {
                masked.push_str(&out[last..s]);
                masked.push_str(CLIENT);
                masked.extend(out[s..e].matches('\n').map(|_| '\n'));
                counts.client += 1;
                last = e;
            }
            masked.push_str(&out[last..]);
            out = masked;
        }
        (out, counts)
    }
}
