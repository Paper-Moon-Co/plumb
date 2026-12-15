//! Rules and guards: network isolation, admission rules, access roles, secrets,
//! scaling, quotas and the like. They are declared in manifests, not run, so
//! they were never required to belong to a part until now. Computed, no model.

use std::collections::HashSet;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::runnables::{is_test, line_of};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Guard {
    pub id: String,
    /// The object's kind, for example `CiliumNetworkPolicy`.
    pub kind: String,
    pub name: String,
    pub path: String,
    pub line: usize,
}

/// Kinds that are things that run (listed as runnables) or plain data.
const NOT_GUARDS: [&str; 12] = [
    "Deployment",
    "StatefulSet",
    "DaemonSet",
    "Job",
    "CronJob",
    "ConfigMap",
    "Secret",
    "Namespace",
    "Service",
    "PersistentVolumeClaim",
    "List",
    "Kustomization",
];

/// Whether an object kind looks like a rule, a guard or a limit.
pub fn policy_like(kind: &str) -> bool {
    if NOT_GUARDS.contains(&kind) {
        return false;
    }
    let re = Regex::new(
        r"(Policy|Role|Binding|Quota|LimitRange|RuntimeClass|PriorityClass|SecretStore|ExternalSecret|ScaledObject|ScaledJob|Constraint|ConstraintTemplate|Webhook|WebhookConfiguration|Budget|Monitor|Rule|Issuer|Certificate|Autoscaler|ServiceAccount|Authentication|Authorization)$",
    )
    .expect("fixed pattern");
    re.is_match(kind)
}

struct Out<'a> {
    path: &'a str,
    items: &'a mut Vec<Guard>,
}

impl Out<'_> {
    fn add(&mut self, kind: &str, name: &str, line: usize) {
        self.items.push(Guard {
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

/// `files` are (path, text) of exported files.
pub fn find<'a>(files: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<Guard> {
    let mut items = Vec::new();
    for (path, text) in files {
        if is_test(path) {
            continue;
        }
        let file = path.rsplit('/').next().unwrap_or(path);
        let mut out = Out {
            path,
            items: &mut items,
        };
        if file.ends_with(".yml") || file.ends_with(".yaml") {
            if !path.contains(".github/workflows/") && !file.contains("compose") {
                yaml(&mut out, text);
            }
        } else if file.ends_with(".json") {
            if let Ok(v) = serde_json::from_str::<Value>(text) {
                json(&mut out, &v, text, 0);
            }
        } else if file.ends_with(".tf") {
            terraform(&mut out, text);
        }
    }
    // An object repeated across overlays is one thing.
    let mut seen = HashSet::new();
    items.retain(|g| seen.insert((g.kind.clone(), g.name.clone())));
    for (i, g) in items.iter_mut().enumerate() {
        g.id = format!("G{}", i + 1);
    }
    items
}

fn yaml(out: &mut Out, text: &str) {
    let mut kind: Option<(String, usize)> = None;
    let mut name: Option<String> = None;
    let mut in_metadata = false;
    for (i, l) in text.lines().chain(std::iter::once("---")).enumerate() {
        if l.starts_with("---") {
            if let Some((k, line)) = kind.take() {
                if policy_like(&k) {
                    out.add(&k, name.as_deref().unwrap_or("?"), line);
                }
            }
            name = None;
            in_metadata = false;
        } else if let Some(k) = l.strip_prefix("kind:") {
            kind = Some((k.trim().trim_matches(['"', '\'']).into(), i + 1));
        } else if !l.starts_with(' ') {
            in_metadata = l.starts_with("metadata:");
        } else if in_metadata && name.is_none() {
            name = l.strip_prefix("  name:").map(|n| n.trim().into());
        }
    }
}

/// Any object with a policy-like `kind`, at any depth.
fn json(out: &mut Out, v: &Value, text: &str, depth: usize) {
    if depth > 6 {
        return;
    }
    match v {
        Value::Object(o) => {
            if let Some(kind) = o.get("kind").and_then(Value::as_str) {
                if policy_like(kind) {
                    let name = o
                        .get("metadata")
                        .and_then(|m| m.get("name"))
                        .or_else(|| o.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("?");
                    let line = if name == "?" {
                        line_of(text, &format!("\"{kind}\""))
                    } else {
                        line_of(text, &format!("\"{name}\""))
                    };
                    out.add(kind, name, line);
                }
            }
            for child in o.values() {
                json(out, child, text, depth + 1);
            }
        }
        Value::Array(a) => {
            for child in a {
                json(out, child, text, depth + 1);
            }
        }
        _ => {}
    }
}

fn terraform(out: &mut Out, text: &str) {
    let re = Regex::new(r#"^resource\s+"([a-z0-9_]+)"\s+"([^"]+)""#).expect("fixed pattern");
    let words = [
        "iam",
        "security_group",
        "policy",
        "role",
        "kms",
        "secret",
        "network_acl",
        "firewall",
    ];
    for (i, l) in text.lines().enumerate() {
        if let Some(c) = re.captures(l) {
            if words.iter().any(|w| c[1].contains(w)) {
                out.add(&c[1], &c[2], i + 1);
            }
        }
    }
}
