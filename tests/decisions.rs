mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use plumb::cite::Snapshot;
use plumb::corrections::{self, Action, Corrections};
use plumb::decisions::{self, DecisionsBuilt};
use plumb::gather::{Gathered, Manifest};
use plumb::mask::Masker;
use plumb::propose::{self, Built};
use plumb::steps::Options;
use plumb::{export, owner, relate, report};
use serde_json::{json, Value};

const README: &str = "# Crumb & Co.\nCrumb & Co. takes orders online, bakes to a schedule and delivers in town.\nOrders used to get lost between text and paper.\n";
const ADR1: &str = "# 1. One queue for every order\nStatus: accepted\nWe will put every order in one queue (src/orders/queue.py).\nWe considered keeping a paper list for phone orders and rejected it.\nBefore the queue we lost about one order a week.\nEvery order is baked once.\n";
const ADR2: &str = "# 2. Orders close at 4 pm\nStatus: superseded by ADR 3\nOrders close at 4 pm for the next morning (src/baking/plan.py).\nWe have never had a cutoff before.\n";
const ADR3: &str =
    "# 3. Orders close at 3 pm\nStatus: accepted\nSupersedes ADR 2.\nMove the cutoff to 3 pm.\n";
const ADR4: &str = "# 4. Weekend cutoff\nStatus: accepted\nSupersedes: Orders close at 4 pm\nOn Saturday orders close at noon.\n";
const MAIN: &str = "if __name__ == \"__main__\":\n    pass\n";

/// The invented bakery, with a history that has a revert, churn after a
/// decision record, and records that supersede one another.
fn bakery() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (tmp, repo) = repo(&[
        ("README.md", README),
        ("src/orders/queue.py", MAIN),
        ("src/baking/plan.py", MAIN),
    ]);
    put(&repo, "docs/decisions/0001-one-queue.md", ADR1);
    commit(&repo, "Record the one queue decision");
    put(&repo, "docs/decisions/0002-cutoff.md", ADR2);
    commit(&repo, "Record the cutoff");
    put(&repo, "src/baking/plan.py", &format!("{MAIN}# 4 pm\n"));
    commit(&repo, "Close orders at 4 pm (ADR 2)");
    git(&repo, &["revert", "--no-edit", "HEAD"]);
    for i in 0..3 {
        put(&repo, "src/orders/queue.py", &format!("{MAIN}# tune {i}\n"));
        commit(&repo, &format!("Tune queue {i}"));
    }
    put(&repo, "src/orders/queue.py", &format!("{MAIN}# phones\n"));
    commit(&repo, "Phone orders use the queue (ADR 1)");
    put(&repo, "docs/decisions/0003-earlier-cutoff.md", ADR3);
    commit(&repo, "Record the 3 pm cutoff: ADR 3 supersedes ADR 2");
    put(&repo, "docs/decisions/0004-weekend.md", ADR4);
    commit(&repo, "Record the weekend cutoff");
    let out = tmp.path().join("out");
    gather_into(&repo, &out, config()).unwrap();
    (tmp, repo, out)
}

fn part(name: &str, problem: Value, runs: &[&str]) -> Value {
    json!({"name": name, "kind": "code",
           "does": cited("Does its job.", "README.md", 2, "takes orders online"),
           "problem": problem, "why_it_matters": unknown("No record says."),
           "runs": runs, "guards": []})
}

fn build_parts(out: &Path) -> Built {
    let g: Gathered = plumb::gather::read_json(&out.join("gather.json")).unwrap();
    let id = |p: &str| g.runnables.iter().find(|r| r.path == p).unwrap().id.clone();
    let answer = json!({
        "x": unknown("?"), "p": unknown("No document names the problem."), "q": unknown("?"),
        "parts": [
            part("Orders", stated("Orders used to get lost between text and paper.", "README.md", 3, "Orders used to get lost between text and paper."), &[&id("src/orders/queue.py")]),
            part("Baking", unknown("No record says."), &[&id("src/baking/plan.py")]),
            part("Zorbs", stated("Orders used to get lost between text and paper.", "README.md", 3, "Orders used to get lost between text and paper."), &[]),
        ],
        "does_not_add_up": [], "questions": []
    });
    propose::plan(out, &config())
        .unwrap()
        .run(&Fake::new(answer), 1.0)
        .unwrap()
}

fn decision(
    choice: Value,
    reason: Value,
    expected: Value,
    parts: &[&str],
    bet: &str,
    basis: Value,
) -> Value {
    json!({"choice": choice, "alternatives": [], "reason": reason, "expected": expected,
           "fared": unknown("Nothing shows it."), "parts": parts, "bet": bet, "bet_basis": basis})
}

fn cluster_answer() -> Value {
    let mut a = decision(
        stated(
            "We will put every order in one queue.",
            "docs/decisions/0001-one-queue.md",
            3,
            "We will put every order in one queue",
        ),
        stated(
            "Before the queue we lost about one order a week.",
            "docs/decisions/0001-one-queue.md",
            5,
            "Before the queue we lost about one order a week.",
        ),
        cited(
            "Every order is baked once.",
            "docs/decisions/0001-one-queue.md",
            6,
            "Every order is baked once.",
        ),
        &["Orders"],
        "settled",
        unknown("No pattern named."),
    );
    a["alternatives"] = json!([
        stated(
            "Keep a paper list for phone orders.",
            "docs/decisions/0001-one-queue.md",
            4,
            "keeping a paper list for phone orders and rejected it"
        ),
        cited(
            "Use a spreadsheet.",
            "docs/decisions/0001-one-queue.md",
            4,
            "keeping a paper list"
        )
    ]);
    a["fared"] = cited(
        "A later commit says phone orders now use the queue.",
        "docs/decisions/0001-one-queue.md",
        2,
        "Status: accepted",
    );
    let b = decision(
        stated(
            "Orders close at 4 pm for the next morning.",
            "docs/decisions/0002-cutoff.md",
            3,
            "Orders close at 4 pm for the next morning",
        ),
        cited(
            "It keeps the bakers at home.",
            "docs/decisions/0002-cutoff.md",
            4,
            "never had a cutoff",
        ),
        unknown("Not written down."),
        &["Baking", "No such part"],
        "novel",
        cited(
            "The bakery had no cutoff before.",
            "docs/decisions/0002-cutoff.md",
            4,
            "We have never had a cutoff before.",
        ),
    );
    let c = decision(
        stated(
            "On Saturday orders close at noon.",
            "docs/decisions/0004-weekend.md",
            4,
            "On Saturday orders close at noon.",
        ),
        unknown("-"),
        unknown("-"),
        &[],
        "novel",
        inferred_empty("It feels new."),
    );
    let d = decision(
        stated(
            "Orders are encrypted on disk.",
            "docs/decisions/0001-one-queue.md",
            2,
            "This sentence is not in the file at all.",
        ),
        unknown("-"),
        unknown("-"),
        &["Orders"],
        "settled",
        unknown("-"),
    );
    json!({"decisions": [a, b, c, d],
           "questions": [{"text": "What happens to the regulars if orders are taken until the oven opens?", "part": "Baking"},
                         {"text": "short", "part": ""}]})
}

fn whole_answer() -> Value {
    let e = decision(
        stated(
            "Phone orders now use the queue.",
            "README.md",
            2,
            "takes orders online",
        ),
        unknown("-"),
        unknown("-"),
        &["Orders"],
        "settled",
        unknown("-"),
    );
    json!({"decisions": [e],
           "questions": [{"text": "What happens to the drivers if routes stop being planned by hand?", "part": ""}],
           "problems": [
               {"statement": stated("Orders used to get lost between text and paper.", "README.md", 3, "Orders used to get lost between text and paper."), "parts": ["Orders"]},
               {"statement": cited("Regulars would like standing orders.", "README.md", 2, "takes orders online"), "parts": []}]})
}

fn fake() -> Fake {
    Fake::by(|system, _| {
        if system == decisions::SYSTEM {
            cluster_answer()
        } else {
            whole_answer()
        }
    })
}

fn opts(max: f64) -> Options<'static> {
    Options {
        max_usd: max,
        parallel: 3,
        effort: None,
    }
}

fn run_with(out: &Path, built: &Built, model: &Fake, max: f64) -> DecisionsBuilt {
    let plan = propose::plan(out, &config()).unwrap();
    let computed =
        relate::compute(out, plan.manifest_ref(), plan.gathered_ref(), built, 5).unwrap();
    decisions::run(&plan, built, &computed, model, &opts(max)).unwrap()
}

// ---------- local history signals ----------

#[test]
fn history_signals_find_reverts_citations_churn_and_supersession() {
    let (_tmp, _repo, out) = bakery();
    let m: Manifest = plumb::gather::read_json(&out.join("manifest.json")).unwrap();
    let g: Gathered = plumb::gather::read_json(&out.join("gather.json")).unwrap();
    let masker = Masker::new(&m.client_terms).unwrap();
    let (records, notes) = decisions::compute_signals(&m, &g, &Snapshot::new(&out, &m), &masker);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(records.len(), 4);
    let get = |p: &str| records.iter().find(|r| r.path.ends_with(p)).unwrap();
    let kinds = |r: &decisions::Record| -> Vec<String> {
        r.signals.iter().map(|s| s.kind.clone()).collect()
    };

    let one = get("0001-one-queue.md");
    assert_eq!(one.number, Some(1));
    let k = kinds(one);
    assert!(k.contains(&"cited".to_string()), "{k:?}");
    let churn = one
        .signals
        .iter()
        .find(|s| s.kind == "churn")
        .expect("churn");
    assert!(
        churn.text.contains("src/orders/queue.py (4)"),
        "{}",
        churn.text
    );

    let two = get("0002-cutoff.md");
    let k = kinds(two);
    assert!(k.contains(&"reverted".to_string()), "{k:?}");
    assert!(k.contains(&"superseded-by".to_string()), "{k:?}");
    assert!(
        k.contains(&"undone".to_string()),
        "a commit that cites it speaks of superseding: {k:?}"
    );
    let by: Vec<&str> = two
        .signals
        .iter()
        .filter(|s| s.kind == "superseded-by")
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(
        by.len(),
        2,
        "by number (record 3) and by title (record 4): {by:?}"
    );
    assert!(by.iter().any(|t| t.contains("0003-earlier-cutoff.md")));
    assert!(by.iter().any(|t| t.contains("0004-weekend.md")));

    let three = get("0003-earlier-cutoff.md");
    assert!(three
        .signals
        .iter()
        .any(|s| s.kind == "supersedes" && s.text.contains("0002-cutoff.md")));
    assert!(!kinds(get("0004-weekend.md")).contains(&"reverted".to_string()));
}

// ---------- the run ----------

#[test]
fn step_four_checks_statuses_and_citations_and_keeps_to_one_cap() {
    let (_tmp, _repo, out) = bakery();
    let built = build_parts(&out);
    let model = fake();
    let done = run_with(&out, &built, &model, 5.0);

    // one call for the one cluster of records, and one on the whole
    assert_eq!(done.calls, 2);
    assert_eq!(done.clusters.len(), 1);
    assert_eq!(done.clusters[0].state, "done");
    assert!((done.spent_usd - 1.0).abs() < 1e-9);
    {
        let seen = model.seen.lock().unwrap();
        assert!(seen.iter().all(|s| s.3 > 0.0 && s.3 <= 5.0));
        assert!(seen[0].1.contains("docs/decisions/0002-cutoff.md"));
        assert!(
            seen[0].1.contains("computed, superseded-by"),
            "the computed signals are in the prompt"
        );
        assert_eq!(
            seen[0].2.canonicalize().unwrap(),
            out.join("snapshot").canonicalize().unwrap(),
            "only the masked snapshot is readable"
        );
    }

    let by = |text: &str| {
        done.decisions
            .iter()
            .find(|d| d.choice.text.contains(text))
            .unwrap_or_else(|| panic!("{text}"))
    };
    let one = by("every order in one queue");
    assert_eq!(one.choice.status, "stated");
    assert_eq!(
        one.alternatives.len(),
        1,
        "an alternative is kept only if stated"
    );
    assert!(one.alternatives[0].text.contains("paper list"));
    assert_eq!(one.reason.status, "stated");
    assert_eq!(
        one.expected.status, "unknown",
        "an inferred expectation is dropped to unknown"
    );
    assert!(one.expected.text.is_empty());
    assert_eq!(one.fared.status, "inferred");
    assert_eq!(one.parts, ["Orders"]);
    assert_eq!(one.bet, "settled");
    assert_eq!(one.records, ["docs/decisions/0001-one-queue.md"]);
    assert!(one.id.starts_with("B-") && one.id.len() == 10);

    let two = by("4 pm");
    assert_eq!(
        two.reason.status, "unknown",
        "an inferred reason is dropped"
    );
    assert_eq!(two.bet, "novel");
    assert_eq!(
        two.parts,
        ["Baking"],
        "a part that does not exist is not kept"
    );

    let three = by("noon");
    assert_eq!(
        three.bet, "unclear",
        "a bet with nothing cited is not called novel"
    );
    assert!(three.parts.is_empty());

    assert!(
        done.decisions
            .iter()
            .all(|d| !d.choice.text.contains("encrypted")),
        "a decision with a citation that does not match is thrown away"
    );
    assert!(done
        .bad_citations
        .iter()
        .any(|b| b.reason.contains("quote is not on those lines")));
    // dropped reasons, counted and kept
    assert!(done
        .dropped
        .iter()
        .any(|d| d.reason.contains("an inferred reason")));
    assert!(done
        .dropped
        .iter()
        .any(|d| d.reason.contains("alternative is kept only if")));
    assert!(done
        .dropped
        .iter()
        .any(|d| d.reason.contains("called a bet with nothing cited")));
    assert_eq!(done.inferred_reasons_dropped, 2);

    // the whole call added one more decision, and the problems
    assert!(done
        .decisions
        .iter()
        .any(|d| d.choice.text.contains("Phone orders")));
    assert_eq!(done.problems.len(), 2);
    assert!(done.problems.iter().any(|p| p.parts.is_empty()));
    // questions: the short one is not a question; ids are stable
    assert_eq!(done.counterfactuals.len(), 2);
    assert_eq!(done.counterfactuals[0].part.as_deref(), Some("Baking"));
    assert_eq!(
        done.counterfactuals[0].id,
        decisions::question_id(&done.counterfactuals[0].text)
    );
    // saved
    let saved = decisions::load(&out).unwrap();
    assert_eq!(saved.decisions.len(), done.decisions.len());
    assert!(out.join("decisions_answers.json").exists());
}

#[test]
fn the_shared_cap_stops_further_calls() {
    let (_tmp, _repo, out) = bakery();
    let built = build_parts(&out);
    let model = fake();
    // each call is charged 0.5; a cap of 0.5 pays for one call only
    let done = run_with(&out, &built, &model, 0.5);
    assert_eq!(done.calls, 1, "the call on the whole is not made");
    assert!(done.whole_note.contains("cap"), "{}", done.whole_note);
    assert!(done.stopped.is_some());
    assert!(done.spent_usd <= 0.5 + 1e-9);
    let seen = model.seen.lock().unwrap();
    assert!(
        (seen[0].3 - 0.25).abs() < 1e-9,
        "the cluster is given half: {}",
        seen[0].3
    );
    drop(seen);
    // and a tiny cap asks nothing
    let model = fake();
    let done = run_with(&out, &built, &model, 0.04);
    assert_eq!(done.calls, 0);
    assert_eq!(done.clusters[0].state, "skipped");
    assert!(model.seen.lock().unwrap().is_empty());
}

#[test]
fn corrections_survive_a_rerun() {
    let (_tmp, _repo, out) = bakery();
    let built = build_parts(&out);
    let first = run_with(&out, &built, &fake(), 5.0);
    let one = first
        .decisions
        .iter()
        .find(|d| d.choice.text.contains("one queue"))
        .unwrap()
        .id
        .clone();
    let two = first
        .decisions
        .iter()
        .find(|d| d.choice.text.contains("4 pm"))
        .unwrap()
        .id
        .clone();
    let ids: Vec<String> = first.decisions.iter().map(|d| d.id.clone()).collect();
    corrections::correct_bet(&out, &one, Action::Confirm, &ids).unwrap();
    corrections::correct_bet(&out, &two, Action::Reject, &ids).unwrap();
    corrections::correct_bet(
        &out,
        &two.to_lowercase(),
        Action::Edit("a cutoff, not a bet".into()),
        &ids,
    )
    .unwrap();
    assert!(corrections::correct_bet(&out, "B-nope", Action::Confirm, &ids).is_err());
    let c = Corrections::load(&out).unwrap();
    assert!(c.bet_confirmed(&one) && c.bet_rejected(&two));
    assert_eq!(
        c.bet(&two).unwrap().edited.as_deref(),
        Some("a cutoff, not a bet")
    );

    // the same answer again: the rejected bet stays out, the confirmed one stays in
    let second = run_with(&out, &built, &fake(), 5.0);
    assert!(second.decisions.iter().all(|d| d.id != two));
    assert!(second
        .dropped
        .iter()
        .any(|d| d.reason == "rejected by the owner"));
    assert!(second.decisions.iter().any(|d| d.id == one && !d.carried));

    // an answer that no longer repeats the confirmed decision: it is carried
    let thin = Fake::by(|_, _| json!({"decisions": [], "questions": [], "problems": []}));
    let third = run_with(&out, &built, &thin, 5.0);
    let kept = third
        .decisions
        .iter()
        .find(|d| d.id == one)
        .expect("a confirmed decision is not lost");
    assert!(kept.carried);
    assert!(third.decisions.iter().all(|d| d.id != two));
    // corrections.json keeps the old part corrections format
    let text = fs::read_to_string(out.join("corrections.json")).unwrap();
    assert!(text.contains("\"bets\""), "{text}");
}

#[test]
fn the_owners_problem_goes_to_prompts_only_marked_as_theirs() {
    let (_tmp, _repo, out) = bakery();
    let built = build_parts(&out);
    let model = fake();
    run_with(&out, &built, &model, 5.0);
    assert!(
        model
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|s| !s.1.contains("written by the owner")),
        "nothing about the owner's problem unless the owner wrote one"
    );
    owner::apply(
        &out,
        &owner::Owner::validate(
            &json!({"p": "Orders get lost between text and paper at Crumb & Co."}),
        )
        .unwrap(),
    )
    .unwrap();
    let model = fake();
    run_with(&out, &built, &model, 5.0);
    for s in model.seen.lock().unwrap().iter() {
        assert!(
            s.1.contains("as written by the owner (authoritative"),
            "{}",
            s.1
        );
        assert!(s.1.contains("Orders get lost between text and paper"));
        assert!(
            s.0.contains("authoritative"),
            "the system prompt says how to treat it"
        );
    }
    // step 2 and step 3 prompts carry it too
    let plan = propose::plan(&out, &config()).unwrap();
    assert!(plan.prompt.contains("authoritative") && plan.prompt.contains("text and paper at"));
    let m2 = Fake::by(|_, _| json!({"steps": [], "relations": []}));
    let computed =
        relate::compute(&out, plan.manifest_ref(), plan.gathered_ref(), &built, 5).unwrap();
    plumb::steps::run(&plan, &built, &computed, &m2, &opts(5.0)).unwrap();
    assert!(m2
        .seen
        .lock()
        .unwrap()
        .iter()
        .all(|s| s.1.contains("authoritative")));
    // a prompt that would name a client is refused
    let mut c = Corrections::load(&out).unwrap();
    c.problem_owner = Some("Acme Corp orders get lost".into());
    c.save(&out).unwrap();
    let plan = propose::plan(&out, &config());
    assert!(plan.is_err(), "the step 2 prompt would name a client");
}

// ---------- gaps ----------

#[test]
fn gaps_are_computed_from_what_is_known() {
    let (_tmp, _repo, out) = bakery();
    let built = build_parts(&out);
    let g: Gathered = plumb::gather::read_json(&out.join("gather.json")).unwrap();
    let mut c = Corrections::default();
    // P unknown: names cannot be compared
    let h = decisions::holes(&built, &g, &c, None);
    assert!(!h.p_known);
    assert_eq!(h.parts_no_problem, ["Baking"]);
    assert!(h.names_no_word.is_empty());
    assert!(h.unplaced_runs.iter().all(|r| r.id.starts_with('R')));

    c.problem_owner = Some(
        "Orders get lost between text and paper, and nobody knows which loaf is whose.".into(),
    );
    let h = decisions::holes(&built, &g, &c, None);
    assert!(h.p_known);
    let names: Vec<&str> = h.names_no_word.iter().map(|n| n.name.as_str()).collect();
    // "Orders" shares a word with the problem; "Baking" has no problem and no word; "Zorbs" has the same problem text as Orders
    assert!(names.contains(&"Baking"), "{names:?}");
    assert!(!names.contains(&"Orders"));
    assert!(
        h.p_words_unused.contains(&"loaf".to_string())
            || h.p_words_unused.contains(&"whose".to_string()),
        "{:?}",
        h.p_words_unused
    );
    assert!(
        !h.p_words_unused.contains(&"paper".to_string()),
        "a part's problem uses it"
    );

    // rejected parts are not compared
    corrections::correct(
        &out,
        "Baking",
        Action::Reject,
        &["Orders".into(), "Baking".into(), "Zorbs".into()],
    )
    .unwrap();
    let c2 = Corrections::load(&out).unwrap();
    let h = decisions::holes(&built, &g, &c2, None);
    assert!(h.parts_no_problem.is_empty());

    // with step 4: problems no part solves, decisions naming no part
    let done = run_with(&out, &built, &fake(), 5.0);
    let h = decisions::holes(&built, &g, &Corrections::default(), Some(&done));
    assert_eq!(h.problems_no_part.len(), 1);
    // one names no part; another named only the part the owner rejected above
    assert_eq!(h.decisions_no_part.len(), 2);
}

// ---------- report and export ----------

#[test]
fn the_report_groups_decisions_by_part_without_evidence_lines() {
    let (_tmp, _repo, out) = bakery();
    let built = build_parts(&out);
    let done = run_with(&out, &built, &fake(), 5.0);
    let one = done
        .decisions
        .iter()
        .find(|d| d.choice.text.contains("one queue"))
        .unwrap()
        .id
        .clone();
    corrections::correct_bet(&out, &one, Action::Confirm, std::slice::from_ref(&one)).unwrap();
    owner::apply(
        &out,
        &owner::Owner::validate(&json!({"p": "Orders get lost between text and paper.",
            "answers": {&done.counterfactuals[0].id: "The regulars would stay."}}))
        .unwrap(),
    )
    .unwrap();
    let md = fs::read_to_string(report::write(&out).unwrap()).unwrap();
    let a = md.find("## Decisions and bets").expect("section");
    let b = md[a..].find("## Runs or guards").unwrap() + a;
    let section = &md[a..b];
    assert!(
        section.contains("### Orders")
            && section.contains("### Baking")
            && section.contains("### No part named"),
        "{section}"
    );
    assert!(section.contains("**A bet**") && section.contains("*(confirmed by you)*"));
    assert!(section.contains("Rejected: Keep a paper list for phone orders."));
    assert!(
        section.contains("Reason: *(unknown)*") || section.contains("Reason: Before the queue")
    );
    assert!(
        !section.contains("docs/decisions/") && !section.contains("README.md"),
        "no evidence lines in the overview: {section}"
    );
    assert!(section.contains("Your answer: The regulars would stay."));
    assert!(section.contains("Your answer: none yet."));
    // the owner's problem is stated by the owner
    assert!(
        md.contains("Orders get lost between text and paper. *(stated by the owner)*"),
        "{md}"
    );
    let gaps = &md[md.find("## Gaps").expect("gaps")..];
    assert!(gaps.contains("Parts whose problem is unknown: 1 in all: Baking"));
    assert!(gaps.contains("Part names with no word of the problem"));
    assert!(gaps.contains("Things that run with no part: none"));
    assert!(gaps.contains("Stated problems that no part solves"));
    assert!(md.contains("Step 4: 2 calls"));
}

#[test]
fn export_is_schema_two_with_decisions_gaps_and_the_owners_words() {
    let (_tmp, _repo, out) = bakery();
    let built = build_parts(&out);
    let done = run_with(&out, &built, &fake(), 5.0);
    assert_eq!(export::SCHEMA, 2);
    owner::apply(
        &out,
        &owner::Owner::validate(&json!({"p": "Orders get lost between text and paper.",
            "marks": {"part:orders": "confirm", format!("bet:{}", done.decisions[0].id): "reject", "part:nothing": "reject"},
            "answers": {"q:12345678": "ok"}})).unwrap(),
    )
    .unwrap();
    let path = out.join("graph.json");
    let s = export::export(&out, Some(&path), &config()).unwrap();
    assert!(s.decisions_done && s.decisions == done.decisions.len());
    let g: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(g["schema"], 2);
    assert_eq!(g["decisions_done"], true);
    let ds = g["decisions"].as_array().unwrap();
    assert_eq!(ds.len(), done.decisions.len());
    let first = &ds[0];
    assert!(first["id"].as_str().unwrap().starts_with("B-"));
    assert_eq!(first["choice"]["s"], "stated");
    assert!(first["choice"]["c"][0]["p"]
        .as_str()
        .unwrap()
        .starts_with("docs/decisions/"));
    assert_eq!(first["owner"]["rejected"], true);
    let two = ds
        .iter()
        .find(|d| d["choice"]["t"].as_str().unwrap().contains("4 pm"))
        .unwrap();
    assert_eq!(two["bet"], "novel");
    assert!(two["signals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["k"] == "reverted"));
    assert_eq!(g["counterfactuals"].as_array().unwrap().len(), 2);
    assert_eq!(g["holes"]["p_known"], true);
    assert!(g["holes"]["names_no_word"].is_array());
    assert_eq!(g["p"]["s"], "stated");
    assert_eq!(g["p"]["by"], "owner");
    assert_eq!(g["p"]["c"].as_array().unwrap().len(), 0);
    assert_eq!(g["answers"]["q:12345678"], "ok");
    let orders = g["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Orders")
        .unwrap();
    assert_eq!(orders["key"], "orders");
    assert_eq!(orders["owner"]["confirmed"], true);
    assert_eq!(g["generated"]["step4_calls"], 2);
    assert_eq!(g["generated"]["step4_usd"], 1.0);
    assert_eq!(g["open_questions"].as_array().unwrap().len(), 0);
    // no machine paths, no client terms
    let text = g.to_string();
    assert!(!text.contains(out.to_str().unwrap()));
}
