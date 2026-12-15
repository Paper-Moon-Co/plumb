//! Turn a result folder into one self-contained graph file for the viewer.
//! No model, no snapshot: only what the viewer needs, with evidence (a path,
//! lines and a quote) kept for the on-demand level.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{json, Value};

use crate::cite::Citation;
use crate::config::Config;
use crate::corrections::{self, Corrections};
use crate::decisions::{self, DecisionsBuilt};
use crate::gather::{read_json, write_json, Gathered, Manifest};
use crate::mask::Masker;
use crate::propose::{Built, Statement};
use crate::relate::Computed;
use crate::steps::{self, StepsBuilt, KINDS};
use crate::Result;

/// Bumped when the shape of the graph file changes.
pub const SCHEMA: u32 = 2;
pub const FILE: &str = "graph.json";
const MAX_EXAMPLES: usize = 6;
const MAX_NAMES: usize = 12;
const MAX_HOT: usize = 8;

/// What the export wrote, for the command to print.
#[derive(Debug)]
pub struct Summary {
    pub path: PathBuf,
    pub parts: usize,
    pub steps: usize,
    pub relations: usize,
    pub citations: usize,
    pub steps_done: bool,
    pub decisions: usize,
    pub decisions_done: bool,
}

fn status(s: &str) -> &'static str {
    match s {
        "stated" => "stated",
        "inferred" => "inferred",
        _ => "unknown",
    }
}

fn cite(c: &Citation) -> Value {
    let lines = if c.start_line == c.end_line {
        c.start_line.to_string()
    } else {
        format!("{}-{}", c.start_line, c.end_line)
    };
    json!({"p": c.path, "l": lines, "q": c.quote})
}

fn record(s: &Statement) -> Value {
    if s.status == "unknown" {
        // An unknown statement cites nothing, by rule.
        return json!({"s": "unknown", "t": s.text, "c": []});
    }
    json!({"s": status(&s.status), "t": s.text,
           "c": s.citations.iter().map(cite).collect::<Vec<_>>()})
}

/// `YYYY-MM-DD` (UTC) of a time, without a date crate.
fn day(t: SystemTime) -> Option<String> {
    let secs = t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as i64;
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

fn modified(path: &Path) -> Option<String> {
    day(std::fs::metadata(path).ok()?.modified().ok()?)
}

fn optional<T: for<'de> serde::Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    if path.exists() {
        read_json(path).map(Some)
    } else {
        Ok(None)
    }
}

fn walk(v: &Value, path: &mut Vec<String>, f: &mut impl FnMut(&str, &[String])) {
    match v {
        Value::String(s) => f(s, path),
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                path.push(i.to_string());
                walk(x, path, f);
                path.pop();
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                path.push(k.clone());
                walk(x, path, f);
                path.pop();
            }
        }
        _ => {}
    }
}

/// Refuse a graph that still names a client, or one machine path.
pub fn check(graph: &Value, masker: &Masker, machine: &[String]) -> Result<()> {
    let mut client = Vec::new();
    let mut paths = Vec::new();
    walk(graph, &mut Vec::new(), &mut |s, at| {
        if masker.names_client(s) {
            client.push(at.join("."));
        }
        if machine.iter().any(|m| s.contains(m.as_str())) {
            paths.push(at.join("."));
        }
    });
    if !client.is_empty() {
        return Err(format!(
            "refusing to write: a configured client term survives in {} place(s), for example {}. Nothing was written.",
            client.len(),
            client[0]
        ));
    }
    if !paths.is_empty() {
        return Err(format!(
            "refusing to write: a path from this machine appears in {} place(s), for example {}. Nothing was written.",
            paths.len(),
            paths[0]
        ));
    }
    Ok(())
}

fn machine_paths(dir: &Path, manifest: &Manifest) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    out.push(dir.to_string_lossy().into_owned());
    if let Ok(c) = dir.canonicalize() {
        out.push(c.to_string_lossy().into_owned());
    }
    if let Some(h) = std::env::var_os("HOME") {
        out.push(h.to_string_lossy().into_owned());
    }
    if manifest.repo.starts_with('/') {
        out.push(manifest.repo.clone());
    }
    out.retain(|p| p.len() > 3 && p.starts_with('/'));
    out.sort();
    out.dedup();
    out
}

fn relative_ok(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains(':')
        && !p.split('/').any(|c| c == "..")
}

/// Build the graph value from a result folder. `config` adds client terms to
/// those the folder's manifest recorded.
pub fn build(dir: &Path, config: &Config) -> Result<Value> {
    let built: Built = read_json(&dir.join("build.json"))
        .map_err(|e| format!("{e}\n(export needs the result of `plumb build`, step 2)"))?;
    let manifest: Manifest = read_json(&dir.join("manifest.json"))?;
    let gathered: Option<Gathered> = optional(&dir.join("gather.json"))?;
    let computed: Option<Computed> = optional(&dir.join(crate::relate::FILE))?;
    let steps_built: Option<StepsBuilt> = optional(&dir.join(steps::FILE))?;
    let decisions_built: Option<DecisionsBuilt> = optional(&dir.join(decisions::FILE))?;
    let corrections = Corrections::load(dir)?;

    let mut terms = manifest.client_terms.clone();
    terms.extend(config.client_terms.iter().cloned());
    terms.sort();
    terms.dedup();
    let masker = Masker::new(&terms)?;

    let names: HashSet<&str> = built.parts.iter().map(|p| p.name.as_str()).collect();
    let mut skipped_relations = 0usize;

    // Relations and steps by part.
    let mut rels: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    let mut cross: Vec<Value> = Vec::new();
    let rel_value = |from: &str, to: &str, kind: &str, st: &Statement| -> Option<Value> {
        if !KINDS.contains(&kind) || !names.contains(to) || !names.contains(from) || from == to {
            return None;
        }
        let mut v = record(st);
        let o = v.as_object_mut().expect("object");
        o.insert("from".into(), from.into());
        o.insert("to".into(), to.into());
        o.insert("kind".into(), kind.into());
        Some(v)
    };
    if let Some(sb) = &steps_built {
        for ps in &sb.parts {
            for r in &ps.relations {
                match rel_value(&ps.part, &r.to, &r.kind, &r.statement) {
                    Some(v) => {
                        rels.entry(&ps.part).or_default().push(v);
                    }
                    None => skipped_relations += 1,
                }
            }
        }
        for r in &sb.cross {
            match rel_value(&r.from, &r.to, &r.kind, &r.statement) {
                Some(v) => {
                    cross.push(v);
                }
                None => skipped_relations += 1,
            }
        }
    }

    let part_files: BTreeMap<&str, &crate::relate::PartFiles> = computed
        .iter()
        .flat_map(|c| &c.parts)
        .map(|p| (p.name.as_str(), p))
        .collect();

    let mut parts = Vec::new();
    for p in &built.parts {
        let ps = steps_built
            .as_ref()
            .and_then(|s| s.parts.iter().find(|x| x.part == p.name));
        let (state, note) = match (&steps_built, ps) {
            (None, _) | (Some(_), None) => ("missing", "steps: not yet worked out".to_string()),
            (Some(_), Some(x)) => (
                match x.state.as_str() {
                    "done" => "done",
                    "failed" => "failed",
                    "skipped" => "skipped",
                    _ => "failed",
                },
                x.note.clone(),
            ),
        };
        let steps_json: Vec<Value> = ps
            .map(|x| {
                x.steps
                    .iter()
                    .map(|s| {
                        let mut v = record(&s.statement);
                        let o = v.as_object_mut().expect("object");
                        o.insert("verb".into(), s.verb.clone().into());
                        o.insert("nouns".into(), json!(s.nouns));
                        v
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rels_json: Vec<Value> = rels
            .remove(p.name.as_str())
            .unwrap_or_default()
            .into_iter()
            .map(|mut v| {
                v.as_object_mut().expect("object").remove("from");
                v
            })
            .collect();
        let corr = corrections.part(&p.name);
        let pf = part_files.get(p.name.as_str());
        let mut hot: Vec<Value> = pf
            .map(|f| {
                f.hot
                    .iter()
                    .take(MAX_HOT)
                    .map(|(path, n)| json!([path, n]))
                    .collect()
            })
            .unwrap_or_default();
        hot.retain(|h| h[0].as_str().is_some_and(relative_ok));
        parts.push(json!({
            "name": p.name,
            "key": corrections::key(&p.name),
            "short": p.name,
            "kind": p.kind,
            "group": if p.kind == "infrastructure" { "infra" } else { "business" },
            "does": record(&p.does),
            "problem": record(&p.problem),
            "why": record(&p.why),
            "steps": steps_json,
            "steps_state": state,
            "steps_note": note,
            "rels": rels_json,
            "files": pf.map_or(0, |f| f.files.len()),
            "commits": pf.map_or(0, |f| f.commits),
            "hot": hot,
            "runs": p.runs.len(),
            "guards": p.guards.len(),
            "owner": {
                "confirmed": p.confirmed || corr.is_some_and(|c| c.confirmed),
                "rejected": corr.is_some_and(|c| c.rejected),
                "edited": corr.and_then(|c| c.edited.clone()),
            },
        }));
    }

    let (imports, cochange, shared) = match &computed {
        Some(c) => (
            c.imports
                .iter()
                .filter(|i| names.contains(i.from.as_str()) && names.contains(i.to.as_str()))
                .map(|i| {
                    json!({"from": i.from, "to": i.to, "edges": i.edges,
                      "ex": i.examples.iter().take(MAX_EXAMPLES)
                        .map(|e| json!({"path": e.path, "line": e.line, "target": e.target}))
                        .collect::<Vec<_>>()})
                })
                .collect::<Vec<_>>(),
            c.cochange
                .iter()
                .filter(|x| names.contains(x.a.as_str()) && names.contains(x.b.as_str()))
                .map(|x| {
                    json!({"a": x.a, "b": x.b, "commits": x.commits,
                      "ac": x.a_commits, "bc": x.b_commits})
                })
                .collect(),
            c.shared_names
                .iter()
                .filter(|x| names.contains(x.a.as_str()) && names.contains(x.b.as_str()))
                .map(|x| {
                    json!({"a": x.a, "b": x.b, "count": x.count,
                      "names": x.names.iter().take(MAX_NAMES).map(|n| &n.name).collect::<Vec<_>>()})
                })
                .collect(),
        ),
        None => (Vec::new(), Vec::new(), Vec::new()),
    };

    let claimed: HashSet<&str> = built
        .parts
        .iter()
        .flat_map(|p| p.runs.iter().chain(&p.guards))
        .map(String::as_str)
        .collect();
    let unplaced = gathered.as_ref().map(|g| {
        json!({
            "runs": g.runnables.iter().filter(|r| !claimed.contains(r.id.as_str())).count(),
            "of_runs": g.runnables.len(),
            "guards": g.guards.iter().filter(|r| !claimed.contains(r.id.as_str())).count(),
            "of_guards": g.guards.len(),
        })
    });

    let reasons = |pick: fn(&crate::propose::Part) -> &Statement| {
        let live = built
            .parts
            .iter()
            .filter(|p| !corrections.rejected(&p.name));
        let (mut stated, mut unknown) = (0, 0);
        for p in live {
            match pick(p).status.as_str() {
                "stated" => stated += 1,
                "unknown" => unknown += 1,
                _ => {}
            }
        }
        json!({"stated": stated, "unknown": unknown})
    };

    let step_spent = steps_built.as_ref().map(|s| s.spent_usd);
    let step4_spent = decisions_built.as_ref().map(|s| s.spent_usd);
    let decisions_json: Vec<Value> = decisions_built
        .iter()
        .flat_map(|d| {
            d.decisions.iter().map(|x| {
                let corr = corrections.bet(&x.id);
                let signals: Vec<Value> = x
                    .records
                    .iter()
                    .filter_map(|path| d.records.iter().find(|r| &r.path == path))
                    .flat_map(|r| {
                        r.signals
                            .iter()
                            .map(|s| json!({"k": s.kind, "t": s.text, "p": r.path}))
                    })
                    .collect();
                json!({
                    "id": x.id,
                    "choice": record(&x.choice),
                    "alts": x.alternatives.iter().map(record).collect::<Vec<_>>(),
                    "reason": record(&x.reason),
                    "expected": record(&x.expected),
                    "fared": record(&x.fared),
                    "parts": x.parts.iter().filter(|n| names.contains(n.as_str())).collect::<Vec<_>>(),
                    "bet": x.bet,
                    "basis": record(&x.bet_basis),
                    "records": x.records,
                    "signals": signals,
                    "carried": x.carried,
                    "owner": {
                        "confirmed": corr.is_some_and(|c| c.confirmed),
                        "rejected": corr.is_some_and(|c| c.rejected),
                        "edited": corr.and_then(|c| c.edited.clone()),
                    },
                })
            })
        })
        .collect();
    let counterfactuals_json: Vec<Value> = decisions_built
        .iter()
        .flat_map(|d| &d.counterfactuals)
        .map(|q| {
            json!({"id": q.id, "t": q.text, "part": q.part,
            "a": corrections.answers.get(&q.id)})
        })
        .collect();
    let h = decisions::holes(
        &built,
        gathered.as_ref().unwrap_or(&Gathered::empty()),
        &corrections,
        decisions_built.as_ref(),
    );
    let holes_json = json!({
        "p_known": h.p_known,
        "parts_no_problem": h.parts_no_problem,
        "problems_no_part": h.problems_no_part.iter().map(record).collect::<Vec<_>>(),
        "p_words_unused": h.p_words_unused,
        "names_no_word": h.names_no_word.iter().map(|n| json!({"kind": n.kind, "name": n.name})).collect::<Vec<_>>(),
        "unplaced_runs": h.unplaced_runs.iter().map(|r| json!({"kind": r.kind, "name": r.name})).collect::<Vec<_>>(),
        "unplaced_guards": h.unplaced_guards.iter().map(|r| json!({"kind": r.kind, "name": r.name})).collect::<Vec<_>>(),
        "decisions_no_part": h.decisions_no_part,
        "gathered": gathered.is_some(),
    });
    let owner_p = corrections
        .problem_owner
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let (p_json, p_model) = match owner_p {
        Some(t) => (
            json!({"s": "stated", "t": t, "c": [], "by": "owner"}),
            Some(record(&built.p)),
        ),
        None => (record(&built.p), None),
    };
    let open_questions: Vec<Value> = built
        .questions
        .iter()
        .map(|q| {
            json!({"id": crate::owner::question_id(q), "t": q,
            "a": corrections.answers.get(&crate::owner::question_id(q))})
        })
        .collect();
    let commit = built.commit.clone();
    let graph = json!({
        "schema": SCHEMA,
        "generated": {
            "repo": gathered.as_ref().map(|g| g.name.clone()).unwrap_or_default(),
            "commit": commit,
            "commit_short": commit.chars().take(7).collect::<String>(),
            "model": built.model,
            "steps_model": steps_built.as_ref().map(|s| s.model.clone()),
            "spend_usd": ((built.cost_usd.unwrap_or(0.0) + step_spent.unwrap_or(0.0) + step4_spent.unwrap_or(0.0)) * 100.0).round() / 100.0,
            "spend_known": built.cost_usd.is_some(),
            "step2_usd": built.cost_usd,
            "step3_usd": step_spent,
            "step3_calls": steps_built.as_ref().map(|s| s.calls),
            "step4_usd": step4_spent,
            "step4_calls": decisions_built.as_ref().map(|s| s.calls),
            "decisions_built": modified(&dir.join(decisions::FILE)).filter(|_| decisions_built.is_some()),
            "built": modified(&dir.join("build.json")),
            "steps_built": modified(&dir.join(steps::FILE)).filter(|_| steps_built.is_some()),
            "exported": day(SystemTime::now()),
            "history": gathered.as_ref().map(|g| json!({
                "first": g.history.first, "last": g.history.last, "commits": g.history.commits})),
            "plumb": env!("CARGO_PKG_VERSION"),
        },
        "steps_done": steps_built.is_some(),
        "x": record(&built.x),
        "p": p_json,
        "p_model": p_model,
        "decisions_done": decisions_built.is_some(),
        "decisions": decisions_json,
        "counterfactuals": counterfactuals_json,
        "holes": holes_json,
        "open_questions": open_questions,
        "answers": corrections.answers,
        "q": record(&built.q),
        "parts": parts,
        "cross": cross,
        "imports": imports,
        "cochange": cochange,
        "shared": shared,
        "gaps": built.gaps.iter().map(record).collect::<Vec<_>>(),
        "questions": built.questions,
        "unplaced": unplaced,
        "reasons": {"problem": reasons(|p| &p.problem), "why": reasons(|p| &p.why)},
        "counts": {
            "files_read": manifest.files.len(),
            "files_left_out": manifest.excluded.len(),
            "masked": {"client": manifest.masked.client, "email": manifest.masked.email,
                       "secret": manifest.masked.secret},
            "dropped": built.dropped.len(),
            "bad_citations": built.bad_citations.len(),
            "inferred_reasons_dropped": built.inferred_reasons_dropped,
            "steps_dropped": steps_built.as_ref().map_or(0, |s| s.dropped.len()),
            "steps_bad_citations": steps_built.as_ref().map_or(0, |s| s.bad_citations.len()),
            "decisions_dropped": decisions_built.as_ref().map_or(0, |s| s.dropped.len()),
            "decisions_bad_citations": decisions_built.as_ref().map_or(0, |s| s.bad_citations.len()),
            "relations_skipped": skipped_relations,
        },
    });

    // Evidence must point at repository-relative paths only.
    let mut bad_path = false;
    walk_cites(&graph, &mut |p| bad_path |= !relative_ok(p));
    if bad_path {
        return Err(
            "refusing to write: a citation path is not repository-relative. Nothing was written."
                .into(),
        );
    }
    check(&graph, &masker, &machine_paths(dir, &manifest))?;
    Ok(graph)
}

/// Visit the `p` of every citation object (`{p, l, q}`).
fn walk_cites(v: &Value, f: &mut impl FnMut(&str)) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| walk_cites(x, f)),
        Value::Object(o) => {
            if let (Some(Value::String(p)), Some(Value::String(_)), Some(Value::String(_))) =
                (o.get("p"), o.get("l"), o.get("q"))
            {
                f(p);
            }
            o.values().for_each(|x| walk_cites(x, f));
        }
        _ => {}
    }
}

/// Write the graph file. Returns what was written.
pub fn export(dir: &Path, out: Option<&Path>, config: &Config) -> Result<Summary> {
    let graph = build(dir, config)?;
    let path = out.map_or_else(|| dir.join(FILE), Path::to_path_buf);
    write_json(&path, &graph)?;
    let parts = graph["parts"].as_array().map_or(0, Vec::len);
    let mut steps = 0;
    let mut cites = 0;
    if let Some(ps) = graph["parts"].as_array() {
        for p in ps {
            steps += p["steps"].as_array().map_or(0, Vec::len);
        }
    }
    walk_cites(&graph, &mut |_| cites += 1);
    let relations = graph["parts"].as_array().map_or(0, |ps| {
        ps.iter()
            .map(|p| p["rels"].as_array().map_or(0, Vec::len))
            .sum::<usize>()
    }) + graph["cross"].as_array().map_or(0, Vec::len);
    Ok(Summary {
        path,
        parts,
        steps,
        relations,
        citations: cites,
        steps_done: graph["steps_done"].as_bool().unwrap_or(false),
        decisions: graph["decisions"].as_array().map_or(0, Vec::len),
        decisions_done: graph["decisions_done"].as_bool().unwrap_or(false),
    })
}
