//! A short Markdown report, readable on an e-ink tablet: no wide tables.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::corrections::{self, Corrections};
use crate::decisions::{self, Decision, DecisionsBuilt};
use crate::gather::{read_json, Gathered, Manifest};
use crate::owner;
use crate::propose::{snapshot_id, Built, Statement};
use crate::relate::Computed;
use crate::steps::{self, StepsBuilt};
use crate::Result;

const FIRST: usize = 3;

fn cites(s: &Statement) -> String {
    s.citations
        .iter()
        .map(|c| {
            if c.start_line == c.end_line {
                format!("`{}:{}`", c.path, c.start_line)
            } else {
                format!("`{}:{}-{}`", c.path, c.start_line, c.end_line)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every statement shows how far it is trusted: stated, inferred or unknown.
fn statement(s: &Statement) -> String {
    match s.status.as_str() {
        "stated" | "inferred" => format!("{} *({})* {}", s.text, s.status, cites(s)),
        _ if s.text.is_empty() => "*(unknown)* Nothing in the evidence says.".into(),
        _ => format!("*(unknown)* {}", s.text),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A statement with its status and no evidence lines: the overview stays short.
fn plain(s: &Statement) -> String {
    match s.status.as_str() {
        "stated" | "inferred" => format!("{} *({})*", s.text, s.status),
        _ if s.text.is_empty() => "*(unknown)*".into(),
        _ => format!("*(unknown)* {}", s.text),
    }
}

fn decision_line(d: &Decision, c: &Corrections) -> String {
    let mut line = format!("- **{}** *({})*", d.choice.text, d.choice.status);
    if let Some(b) = c.bet(&d.id) {
        if b.rejected {
            line.push_str(" *(rejected by you)*");
        } else if b.confirmed {
            line.push_str(" *(confirmed by you)*");
        }
    }
    if d.carried {
        line.push_str(" *(kept from an earlier run)*");
    }
    let _ = write!(line, ". `{}`.", d.id);
    if !d.alternatives.is_empty() {
        let alts: Vec<&str> = d.alternatives.iter().map(|a| a.text.as_str()).collect();
        let _ = write!(line, " Rejected: {}.", alts.join("; "));
    }
    let _ = write!(line, " Reason: {}.", plain(&d.reason));
    let _ = write!(line, " Expected: {}.", plain(&d.expected));
    let _ = write!(line, " How it fared: {}.", plain(&d.fared));
    let _ = match d.bet.as_str() {
        "novel" => write!(
            line,
            " **A bet**: no established pattern predicts how it fares."
        ),
        "settled" => write!(line, " Settled: an established pattern applies."),
        _ => write!(line, " Whether it is a bet is unclear."),
    };
    line
}

fn first_three(items: &[String]) -> String {
    if items.is_empty() {
        return "none".into();
    }
    let shown: Vec<&str> = items.iter().take(FIRST).map(String::as_str).collect();
    let more = items.len().saturating_sub(FIRST);
    if more == 0 {
        format!("{} in all: {}", items.len(), shown.join("; "))
    } else {
        format!("{} in all, first three: {}", items.len(), shown.join("; "))
    }
}

fn run_names(ids: &[String], g: &Gathered) -> Vec<String> {
    ids.iter()
        .filter_map(|id| g.runnables.iter().find(|r| &r.id == id))
        .map(|r| format!("{} {}", r.kind, r.name))
        .collect()
}

fn guard_names(ids: &[String], g: &Gathered) -> Vec<String> {
    ids.iter()
        .filter_map(|id| g.guards.iter().find(|r| &r.id == id))
        .map(|r| format!("{} {}", r.kind, r.name))
        .collect()
}

struct View<'a> {
    m: &'a Manifest,
    g: &'a Gathered,
    built: Option<&'a Built>,
    steps: Option<&'a StepsBuilt>,
    decisions: Option<&'a DecisionsBuilt>,
    computed: Option<&'a Computed>,
    corrections: &'a Corrections,
    stale: bool,
}

fn reasons_summary(b: &Built, owner_p: bool) -> String {
    let mut reasons = vec![&b.p];
    for p in &b.parts {
        reasons.push(&p.problem);
        reasons.push(&p.why);
    }
    let mut stated = reasons.iter().filter(|r| r.status == "stated").count();
    if owner_p && b.p.status != "stated" {
        stated += 1;
    }
    let unknown = reasons.len() - stated;
    format!(
        "Reasons (the problem, and why each part matters): {stated} stated, {unknown} unknown. {} inferred reasons were dropped to unknown, because only a stated reason is kept.",
        b.inferred_reasons_dropped
    )
}

fn part_computed(o: &mut String, name: &str, c: &Computed) {
    let key = corrections::key(name);
    let is = |n: &str| corrections::key(n) == key;
    let _ = writeln!(o, "**Computed signals** *(computed, no model)*:\n");
    if let Some(p) = c.parts.iter().find(|p| is(&p.name)) {
        let _ = writeln!(
            o,
            "- owns {} files; {} commits touch them",
            p.files.len(),
            p.commits
        );
        for (f, n) in p.hot.iter().take(1) {
            let _ = writeln!(o, "- changes most: `{f}` in {n} commits");
        }
    }
    for i in c
        .imports
        .iter()
        .filter(|i| is(&i.from) || is(&i.to))
        .take(FIRST)
    {
        let e = i.examples.first();
        let at = e.map_or(String::new(), |e| format!(", e.g. `{}:{}`", e.path, e.line));
        let _ = writeln!(
            o,
            "- imports: {} to {}, {} edges{at}",
            i.from, i.to, i.edges
        );
    }
    for r in c
        .cochange
        .iter()
        .filter(|r| is(&r.a) || is(&r.b))
        .take(FIRST)
    {
        let _ = writeln!(
            o,
            "- changed together: {} and {}, {} commits ({}%)",
            r.a, r.b, r.commits, r.degree
        );
    }
    for r in c
        .shared_names
        .iter()
        .filter(|r| is(&r.a) || is(&r.b))
        .take(FIRST)
    {
        let first = r.names.first().map_or(String::new(), |n| {
            format!(", e.g. `{}` at `{}:{}`", n.name, n.a.path, n.a.line)
        });
        let _ = writeln!(o, "- shared names: {} and {}, {}{first}", r.a, r.b, r.count);
    }
    if let Some(r) = c.ranking.iter().find(|r| is(&r.part)) {
        for d in r.defs.iter().take(FIRST) {
            let _ = writeln!(
                o,
                "- leaned on: {} `{}` (`{}:{}`), mentioned in {} other files, {} of other parts",
                d.kind, d.name, d.path, d.line, d.files, d.other_parts
            );
        }
    }
    let _ = writeln!(o);
}

fn render(v: &View) -> String {
    let (m, g) = (v.m, v.g);
    let mut out = String::new();
    let o = &mut out;
    let _ = writeln!(o, "# {}\n", g.name);
    let _ = writeln!(o, "Commit `{}`. Labels: *stated* means the cited text says it. *inferred* is a model's reading with a quote that matched (a matching quote does not prove the claim follows). *unknown* is not settled by the evidence. *computed* was read by plumb with no model.\n", &m.commit[..m.commit.len().min(12)]);

    let _ = writeln!(o, "## Who has what problem\n");
    match v.built {
        Some(b) => {
            match v
                .corrections
                .problem_owner
                .as_deref()
                .filter(|p| !p.trim().is_empty())
            {
                Some(p) => {
                    let _ = writeln!(o, "**Problem.** {} *(stated by the owner)*\n", one_line(p));
                    if b.p.status != "unknown" {
                        let _ = writeln!(
                            o,
                            "**The model's reading of the problem.** {}\n",
                            statement(&b.p)
                        );
                    }
                }
                None => {
                    let _ = writeln!(o, "**Problem.** {}\n", statement(&b.p));
                }
            }
            let _ = writeln!(o, "**Who has it.** {}\n", statement(&b.q));
            let _ = writeln!(o, "**What solves it.** {}\n", statement(&b.x));
            let owner_p = v
                .corrections
                .problem_owner
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty());
            let _ = writeln!(o, "{}\n", reasons_summary(b, owner_p));
        }
        None if v.stale => {
            let _ = writeln!(o, "*(unknown)* The last build was made from a different snapshot. Run `plumb build` again.\n");
        }
        None => {
            let _ = writeln!(
                o,
                "*(unknown)* No model has read this yet. Run `plumb build`.\n"
            );
        }
    }

    if let Some(b) = v.built {
        let _ = writeln!(o, "## The parts\n");
        if b.parts.is_empty() {
            let _ = writeln!(o, "*(unknown)* No part survived the citation check.\n");
        }
        for (i, part) in b.parts.iter().enumerate() {
            let confirmed = part.confirmed || v.corrections.confirmed(&part.name);
            let mark = match (confirmed, part.carried) {
                (true, true) => ", confirmed, kept from an earlier run",
                (true, false) => ", confirmed",
                _ => "",
            };
            let _ = writeln!(o, "### {}. {} ({}{mark})\n", i + 1, part.name, part.kind);
            let _ = writeln!(o, "**Does.** {}\n", statement(&part.does));
            let _ = writeln!(o, "**Problem.** {}\n", statement(&part.problem));
            let _ = writeln!(o, "**Why it matters.** {}\n", statement(&part.why));
            if let Some(note) = v
                .corrections
                .part(&part.name)
                .and_then(|c| c.edited.as_ref())
            {
                let _ = writeln!(o, "**Owner's wording.** {note}\n");
            }
            let _ = writeln!(
                o,
                "**Runs** *(inferred grouping)*: {}. Full list in the appendix.\n",
                first_three(&run_names(&part.runs, g))
            );
            if !part.guards.is_empty() || part.kind == "infrastructure" {
                let _ = writeln!(
                    o,
                    "**Guards** *(inferred grouping)*: {}. Full list in the appendix.\n",
                    first_three(&guard_names(&part.guards, g))
                );
            }
            if let Some(sb) = v.steps {
                match sb.parts.iter().find(|p| p.part == part.name) {
                    Some(ps) if ps.state == "done" => {
                        let _ = writeln!(o, "**How it works.**\n");
                        if ps.steps.is_empty() {
                            let _ = writeln!(o, "*(unknown)* No step survived the citation check.");
                        }
                        for (n, st) in ps.steps.iter().enumerate() {
                            let _ = writeln!(o, "{}. {}", n + 1, statement(&st.statement));
                        }
                        let _ = writeln!(o, "\n**Relations to other parts.**\n");
                        if ps.relations.is_empty() {
                            let _ =
                                writeln!(o, "*(unknown)* No relation survived the citation check.");
                        }
                        for r in &ps.relations {
                            let _ = writeln!(
                                o,
                                "- {} **{}**: {}",
                                r.kind,
                                r.to,
                                statement(&r.statement)
                            );
                        }
                        let _ = writeln!(o);
                    }
                    Some(ps) => {
                        let _ = writeln!(
                            o,
                            "**How it works.** *(unknown)* Not explained: {} ({}).\n",
                            ps.note, ps.state
                        );
                    }
                    None => {
                        let _ = writeln!(
                            o,
                            "**How it works.** *(unknown)* Not part of the last step 3 run.\n"
                        );
                    }
                }
            }
            if let Some(c) = v.computed {
                part_computed(o, &part.name, c);
            }
        }
    }

    if let Some(sb) = v.steps {
        let _ = writeln!(o, "## Relations across parts\n");
        if sb.cross.is_empty() {
            let _ = writeln!(
                o,
                "*(unknown)* {}\n",
                if sb.cross_note.is_empty() {
                    "No relation beyond the per-part ones survived the citation check.".to_string()
                } else {
                    sb.cross_note.clone()
                }
            );
        }
        for r in &sb.cross {
            let _ = writeln!(
                o,
                "- **{}** {} **{}**: {}",
                r.from,
                r.kind,
                r.to,
                statement(&r.statement)
            );
        }
        let _ = writeln!(o);
    }

    if let Some(c) = v.computed {
        let _ = writeln!(o, "## Computed relations, overall\n");
        let _ = writeln!(
            o,
            "*(computed)* {} part pairs import each other, {} pairs changed together in at least {} commits, {} pairs share names. {} files are unowned and {} shared by parts, and left out. {} bulk commits were skipped.\n",
            c.imports.len(), c.cochange.len(), c.min_cochange, c.shared_names.len(), c.unowned_files, c.shared_files, c.skipped_commits
        );
        for i in c.imports.iter().take(5) {
            let _ = writeln!(o, "- imports: {} to {}, {} edges", i.from, i.to, i.edges);
        }
        for r in c.cochange.iter().take(5) {
            let _ = writeln!(
                o,
                "- changed together: {} and {}, {} commits",
                r.a, r.b, r.commits
            );
        }
        let _ = writeln!(o, "\nHow it was worked out: {}\n", c.method);
    }

    if let (Some(b), Some(d)) = (v.built, v.decisions) {
        let _ = writeln!(o, "## Decisions and bets\n");
        let bets = d.decisions.iter().filter(|x| x.bet == "novel").count();
        let _ = writeln!(
            o,
            "{} decisions from {} decision records and the history, {bets} of them look like bets. Evidence is kept in the data (`plumb export`), not shown here. Reasons and expectations are kept only if a document states them.\n",
            d.decisions.len(),
            d.records.len()
        );
        if d.decisions.is_empty() {
            let _ = writeln!(o, "*(unknown)* No decision survived the citation check.\n");
        }
        for part in b.parts.iter().filter(|p| !v.corrections.rejected(&p.name)) {
            let here: Vec<&Decision> = d
                .decisions
                .iter()
                .filter(|x| x.parts.first() == Some(&part.name))
                .collect();
            if here.is_empty() {
                continue;
            }
            let _ = writeln!(o, "### {}\n", part.name);
            for x in here {
                let _ = writeln!(o, "{}", decision_line(x, v.corrections));
            }
            let _ = writeln!(o);
        }
        let loose: Vec<&Decision> = d
            .decisions
            .iter()
            .filter(|x| !x.parts.iter().any(|n| b.parts.iter().any(|p| &p.name == n)))
            .collect();
        if !loose.is_empty() {
            let _ = writeln!(o, "### No part named\n");
            for x in loose {
                let _ = writeln!(o, "{}", decision_line(x, v.corrections));
            }
            let _ = writeln!(o);
        }
        let _ = writeln!(o, "### Counterfactual questions for you\n");
        if d.counterfactuals.is_empty() {
            let _ = writeln!(o, "*(unknown)* None were asked.\n");
        }
        for (i, q) in d.counterfactuals.iter().enumerate() {
            let _ = writeln!(o, "{}. {} `{}`", i + 1, q.text, q.id);
            match v.corrections.answers.get(&q.id) {
                Some(a) => {
                    let _ = writeln!(o, "   Your answer: {}", one_line(a));
                }
                None => {
                    let _ = writeln!(o, "   Your answer: none yet.");
                }
            }
        }
        let _ = writeln!(o);
    } else if v.built.is_some() {
        let _ = writeln!(o, "## Decisions and bets\n");
        let _ = writeln!(
            o,
            "*(unknown)* Step 4 has not been run. Run `plumb build --step 4`.\n"
        );
    }

    let claimed: HashSet<&str> = v
        .built
        .iter()
        .flat_map(|b| &b.parts)
        .flat_map(|p| p.runs.iter().chain(&p.guards))
        .map(String::as_str)
        .collect();
    let loose_runs: Vec<_> = g
        .runnables
        .iter()
        .filter(|r| !claimed.contains(r.id.as_str()))
        .collect();
    let loose_guards: Vec<_> = g
        .guards
        .iter()
        .filter(|r| !claimed.contains(r.id.as_str()))
        .collect();
    let _ = writeln!(o, "## Runs or guards that belong to no part\n");
    let _ = writeln!(
        o,
        "*(computed)* {} of {} things that run, and {} of {} rules and guards, belong to no part. Full lists in the appendix.\n",
        loose_runs.len(),
        g.runnables.len(),
        loose_guards.len(),
        g.guards.len()
    );
    for r in loose_runs.iter().take(FIRST) {
        let _ = writeln!(o, "- {}: {} `{}:{}`", r.kind, r.name, r.path, r.line);
    }
    for r in loose_guards.iter().take(FIRST) {
        let _ = writeln!(o, "- {}: {} `{}:{}`", r.kind, r.name, r.path, r.line);
    }

    if let Some(b) = v.built {
        let h = decisions::holes(b, g, v.corrections, v.decisions);
        let _ = writeln!(o, "\n## Gaps\n");
        let _ = writeln!(o, "*(computed)* What does not line up, found from what is already known with no model. The owner's own problem is used if written.\n");
        let list = |items: &[String]| -> String {
            if items.is_empty() {
                "none".into()
            } else {
                first_three(items)
            }
        };
        let _ = writeln!(
            o,
            "- Parts whose problem is unknown: {}.",
            list(&h.parts_no_problem)
        );
        if v.decisions.is_some() {
            let texts: Vec<String> = h.problems_no_part.iter().map(|s| s.text.clone()).collect();
            let _ = writeln!(
                o,
                "- Stated problems that no part solves: {}.",
                list(&texts)
            );
            let _ = writeln!(
                o,
                "- Decisions that name no part: {}.",
                list(&h.decisions_no_part)
            );
        }
        if h.p_known {
            let _ = writeln!(
                o,
                "- Words of the problem that no part uses: {}.",
                list(&h.p_words_unused)
            );
            let names: Vec<String> = h.names_no_word.iter().map(|n| n.name.clone()).collect();
            let _ = writeln!(
                o,
                "- Part names with no word of the problem: {}.",
                list(&names)
            );
        } else {
            let _ = writeln!(o, "- The problem is unknown, so names cannot be compared with it. Write it in the viewer and run `plumb apply-owner`.");
        }
        let runs: Vec<String> = h
            .unplaced_runs
            .iter()
            .map(|r| format!("{} {}", r.kind, r.name))
            .collect();
        let guards: Vec<String> = h
            .unplaced_guards
            .iter()
            .map(|r| format!("{} {}", r.kind, r.name))
            .collect();
        let _ = writeln!(o, "- Things that run with no part: {}.", list(&runs));
        let _ = writeln!(o, "- Guards with no part: {}.", list(&guards));
    }

    if let Some(b) = v.built {
        let _ = writeln!(o, "\n## What does not add up\n");
        if b.gaps.is_empty() {
            let _ = writeln!(
                o,
                "*(unknown)* Nothing was reported. That is not proof that nothing is wrong."
            );
        }
        for s in &b.gaps {
            let _ = writeln!(o, "- {}", statement(s));
        }
        let _ = writeln!(o, "\n## Questions for you\n");
        for (i, q) in b.questions.iter().enumerate() {
            let _ = writeln!(o, "{}. {q}", i + 1);
            if let Some(a) = v.corrections.answers.get(&owner::question_id(q)) {
                let _ = writeln!(o, "   Your answer: {}", one_line(a));
            }
        }
    }

    let _ = writeln!(o, "\n## What was left out\n");
    let _ = writeln!(
        o,
        "All *computed*. {} files were exported and {} left out.\n",
        m.files.len(),
        m.excluded.len()
    );
    let mut reasons: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for e in &m.excluded {
        let reason = if e.reason.starts_with("document with") {
            "document naming a client".into()
        } else {
            e.reason.clone()
        };
        reasons.entry(reason).or_default().push(&e.path);
    }
    for (reason, paths) in reasons {
        let _ = writeln!(o, "- {reason}: {}; more in manifest.json", paths.len());
    }
    let _ = writeln!(o, "\nMasked: {} client mentions, {} email addresses, {} likely secrets. {} of {} commit messages were left out.\n", m.masked.client, m.masked.email, m.masked.secret, g.history.omitted, g.history.commits);

    if let Some(b) = v.built {
        let _ = writeln!(o, "## Dropped by the citation check\n");
        let _ = writeln!(
            o,
            "{} statements dropped, {} citations failed *(computed)*. The first few:\n",
            b.dropped.len(),
            b.bad_citations.len()
        );
        for d in b.dropped.iter().take(8) {
            let short: String = d.text.chars().take(120).collect();
            let _ = writeln!(o, "- {}: \"{short}\" ({})", d.place, d.reason);
        }
        let cost = b.cost_usd.map_or("unknown".into(), |c| format!("${c:.2}"));
        let _ = writeln!(o, "\nStep 2 model: {}. Cost: {cost}.", b.model);
    }
    if let Some(sb) = v.steps {
        let _ =
            writeln!(
            o,
            "Step 3: {} calls, ${:.2} of a ${:.2} cap. {} statements dropped, {} citations failed.",
            sb.calls, sb.spent_usd, sb.cap_usd, sb.dropped.len(), sb.bad_citations.len()
        );
        if let Some(why) = &sb.stopped {
            let _ = writeln!(o, "\nStep 3 {why}.");
        }
    }
    if let Some(d) = v.decisions {
        let _ = writeln!(
            o,
            "Step 4: {} calls, ${:.2} of a ${:.2} cap. {} statements dropped, {} citations failed, {} inferred reasons dropped.",
            d.calls, d.spent_usd, d.cap_usd, d.dropped.len(), d.bad_citations.len(), d.inferred_reasons_dropped
        );
        if let Some(why) = &d.stopped {
            let _ = writeln!(o, "\nStep 4 {why}.");
        }
        for n in &d.notes {
            let _ = writeln!(o, "\n{n}");
        }
    }

    // The long lists, all in one place.
    if let Some(b) = v.built {
        let _ = writeln!(o, "\n## Appendix: full lists\n");
        let _ = writeln!(o, "**Things that run, by part** *(inferred grouping)*\n");
        for part in &b.parts {
            if !part.runs.is_empty() {
                let _ = writeln!(o, "{}:", part.name);
                for id in &part.runs {
                    if let Some(r) = g.runnables.iter().find(|r| &r.id == id) {
                        let _ = writeln!(o, "- {} {} `{}:{}`", r.kind, r.name, r.path, r.line);
                    }
                }
                let _ = writeln!(o);
            }
        }
        let _ = writeln!(o, "**Rules and guards, by part** *(inferred grouping)*\n");
        for part in &b.parts {
            if !part.guards.is_empty() {
                let _ = writeln!(o, "{}:", part.name);
                for id in &part.guards {
                    if let Some(r) = g.guards.iter().find(|r| &r.id == id) {
                        let _ = writeln!(o, "- {} {} `{}:{}`", r.kind, r.name, r.path, r.line);
                    }
                }
                let _ = writeln!(o);
            }
        }
        let _ = writeln!(o, "**Belonging to no part** *(computed)*\n");
        for r in &loose_runs {
            let _ = writeln!(o, "- {}: {} `{}:{}`", r.kind, r.name, r.path, r.line);
        }
        for r in &loose_guards {
            let _ = writeln!(o, "- {}: {} `{}:{}`", r.kind, r.name, r.path, r.line);
        }
    }
    out
}

pub fn write(dir: &Path) -> Result<PathBuf> {
    let manifest: Manifest = read_json(&dir.join("manifest.json"))?;
    let gathered: Gathered = read_json(&dir.join("gather.json"))?;
    let path = dir.join("build.json");
    let built: Option<Built> = if path.exists() {
        Some(read_json(&path)?)
    } else {
        None
    };
    let id = snapshot_id(&manifest);
    let current = built.as_ref().filter(|b| b.snapshot == id);
    let stale = built.is_some() && current.is_none();
    let steps = steps::load(dir).filter(|s| s.snapshot == id && current.is_some());
    let decisions = decisions::load(dir).filter(|d| d.snapshot == id && current.is_some());
    let computed = Computed::load(dir)
        .ok()
        .filter(|c| c.commit == manifest.commit && current.is_some());
    let corrections = Corrections::load(dir)?;
    let report = dir.join("report.md");
    let view = View {
        m: &manifest,
        g: &gathered,
        built: current,
        steps: steps.as_ref(),
        decisions: decisions.as_ref(),
        computed: computed.as_ref(),
        corrections: &corrections,
        stale,
    };
    std::fs::write(&report, render(&view)).map_err(|e| format!("{}: {e}", report.display()))?;
    Ok(report)
}
