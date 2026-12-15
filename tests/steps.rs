mod common;

use std::fs;
use std::sync::Arc;

use common::*;
use plumb::corrections::{self, Action, Corrections};
use plumb::guards::{self, Guard};
use plumb::propose::{self, resolve_guard, Built};
use plumb::relate;
use plumb::steps::{self, Budget};
use plumb::{report, steps::Options};
use serde_json::{json, Value};

fn md(out: &std::path::Path) -> String {
    fs::read_to_string(report::write(out).unwrap()).unwrap()
}

// ---------- reasons ----------

fn tea() -> (tempfile::TempDir, std::path::PathBuf) {
    let (tmp, repo) = repo(&[
        ("README.md", "# Shop\nOffices run out of tea.\nWe deliver tea to office managers.\nManagers lose a day when the order is late.\n"),
        ("take.py", "if __name__ == \"__main__\":\n    pass\n"),
    ]);
    let out = tmp.path().join("out");
    gather_into(&repo, &out, config()).unwrap();
    (tmp, out)
}

fn part(name: &str, does: Value, problem: Value, why: Value, runs: &[&str]) -> Value {
    json!({"name": name, "kind": "code", "does": does, "problem": problem,
           "why_it_matters": why, "runs": runs, "guards": []})
}

#[test]
fn an_inferred_reason_is_dropped_to_unknown_and_counted() {
    let (_tmp, out) = tea();
    let answer = json!({
        "x": cited("A tea service.", "README.md", 3, "We deliver tea to office managers."),
        "p": cited("Tea is costly.", "README.md", 2, "Offices run out of tea."),
        "q": cited("Office managers.", "README.md", 3, "office managers"),
        "parts": [part(
            "Ordering",
            cited("Takes orders.", "take.py", 1, "if __name__ =="),
            stated("Offices run out of tea.", "README.md", 2, "Offices run out of tea."),
            cited("It saves compute.", "README.md", 4, "Managers lose a day"),
            &["R1"])],
        "does_not_add_up": [], "questions": []
    });
    let built = propose::plan(&out, &config())
        .unwrap()
        .run(&Fake::new(answer), 1.0)
        .unwrap();
    // P was inferred, and so was the part's reason: both become unknown.
    assert_eq!(built.p.status, "unknown");
    assert!(built.p.text.is_empty());
    assert_eq!(built.parts[0].problem.status, "stated");
    assert_eq!(built.parts[0].why.status, "unknown");
    assert!(built.parts[0].why.text.is_empty());
    assert_eq!(built.inferred_reasons_dropped, 2);
    assert_eq!(built.x.status, "inferred", "only reasons are held to this");
    let text = md(&out);
    assert!(text.contains("1 stated, 2 unknown"), "{text}");
    assert!(text.contains("2 inferred reasons were dropped"));
    assert!(
        text.contains("*(stated)*")
            && text.contains("*(unknown)*")
            && text.contains("*(inferred)*")
    );
}

#[test]
fn a_stated_reason_must_stay_close_to_its_quote() {
    let (_tmp, out) = tea();
    let answer = json!({
        "x": unknown("?"), "p": stated("Offices run out of tea.", "README.md", 2, "Offices run out of tea."),
        "q": unknown("?"),
        "parts": [part(
            "Ordering",
            cited("Takes orders.", "take.py", 1, "if __name__ =="),
            stated("Procurement budgets are tight everywhere in industry.", "README.md", 2, "Offices run out of tea."),
            unknown("Not written down."), &[])],
        "does_not_add_up": [], "questions": []
    });
    let built = propose::plan(&out, &config())
        .unwrap()
        .run(&Fake::new(answer), 1.0)
        .unwrap();
    assert_eq!(built.p.status, "stated");
    assert_eq!(built.parts[0].problem.status, "unknown");
    assert_eq!(built.inferred_reasons_dropped, 1);
}

// ---------- guards ----------

const NET: &str = "apiVersion: cilium.io/v2\nkind: CiliumNetworkPolicy\nmetadata:\n  name: allow-dns\n---\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: intake\n---\nkind: ConfigMap\nmetadata:\n  name: plain\n---\napiVersion: external-secrets.io/v1\nkind: ExternalSecret\nmetadata:\n  name: token\n";
const ADMIT: &str = "{\"items\": [{\"apiVersion\": \"admissionregistration.k8s.io/v1\", \"kind\": \"ValidatingAdmissionPolicy\", \"metadata\": {\"name\": \"no-root\"}}, {\"kind\": \"Widget\", \"name\": \"x\"}]}\n";

#[test]
fn guards_are_found_resolved_leniently_and_can_be_unplaced() {
    let (tmp, repo) = repo(&[
        ("README.md", "# Shop\nOffices run out of tea.\n"),
        ("deploy/net.yaml", NET),
        ("deploy/overlay/net.yaml", NET),
        ("policy/admit.json", ADMIT),
        (
            "infra/main.tf",
            "resource \"aws_iam_role\" \"runner\" {\n}\nresource \"aws_s3_bucket\" \"b\" {\n}\n",
        ),
        ("tests/net.yaml", NET),
    ]);
    let out = tmp.path().join("out");
    let (_, _, g) = gather_into(&repo, &out, config()).unwrap();
    let mut found: Vec<String> = g
        .guards
        .iter()
        .map(|x| format!("{} {}", x.kind, x.name))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "CiliumNetworkPolicy allow-dns",
            "ExternalSecret token",
            "ValidatingAdmissionPolicy no-root",
            "aws_iam_role runner"
        ],
        "overlays are one thing; tests and plain kinds are not guards"
    );
    assert!(g.guards.iter().all(|x| x.id.starts_with('G')));
    assert!(!guards::policy_like("Deployment") && !guards::policy_like("ConfigMap"));
    for kind in [
        "HTTPScaledObject",
        "ResourceQuota",
        "RuntimeClass",
        "ClusterRole",
        "SecretStore",
        "CiliumClusterwideNetworkPolicy",
    ] {
        assert!(guards::policy_like(kind), "{kind}");
    }

    let net: &Guard = g.guards.iter().find(|x| x.name == "allow-dns").unwrap();
    let listed = format!(
        "{} {}: {} ({}:{})",
        net.id, net.kind, net.name, net.path, net.line
    );
    let other = g.guards.iter().find(|x| x.name == "token").unwrap();
    for (entry, want) in [
        (net.id.clone(), Some(net.id.clone())),
        (listed, Some(net.id.clone())),
        (
            format!("{} {} ({}:{})", net.kind, net.name, net.path, net.line),
            Some(net.id.clone()),
        ),
        (format!("token ({}:99)", net.path), None),
        (
            format!("token ({}:{})", other.path, other.line),
            Some(other.id.clone()),
        ),
        ("G99".into(), None),
    ] {
        assert_eq!(resolve_guard(&entry, &g.guards), want, "{entry}");
    }

    // One part takes the network policy; the rest are reported unplaced.
    let answer = json!({
        "x": unknown("?"), "p": unknown("?"), "q": unknown("?"),
        "parts": [{"name": "Isolation", "kind": "infrastructure",
            "does": cited("Allows only DNS.", "deploy/net.yaml", 4, "name: allow-dns"),
            "problem": unknown("No record says."), "why_it_matters": unknown("No record says."),
            "runs": [], "guards": [&net.id, "G99"]}],
        "does_not_add_up": [], "questions": []
    });
    let built = propose::plan(&out, &config())
        .unwrap()
        .run(&Fake::new(answer), 1.0)
        .unwrap();
    assert_eq!(built.parts[0].guards, std::slice::from_ref(&net.id));
    let text = md(&out);
    assert!(
        text.contains("3 of 4 rules and guards, belong to no part"),
        "{text}"
    );
    assert!(
        text.contains("**Guards**") && text.contains("1 in all: CiliumNetworkPolicy allow-dns"),
        "{text}"
    );
    assert!(text.contains("## Appendix: full lists") && text.contains("**Belonging to no part**"));
}

// ---------- computed relations ----------

fn two_part_repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let (tmp, repo) = repo(&[
        ("README.md", "# Shop\n"),
        ("intake/main.py", "from review.check import check_everything\nimport os\nQ = os.environ[\"QUEUE_URL\"]\nif __name__ == \"__main__\":\n    check_everything()\n"),
        ("review/main.py", "if __name__ == \"__main__\":\n    pass\n"),
        ("review/check.py", "import os\nQ = os.environ[\"QUEUE_URL\"]\ndef check_everything():\n    pass\n"),
        ("crates/engine/Cargo.toml", "[package]\nname = \"engine\"\n"),
        ("crates/engine/src/lib.rs", "pub mod rules;\n"),
        ("crates/engine/src/rules.rs", "pub fn apply_rules() {}\n"),
        ("crates/gate/Cargo.toml", "[package]\nname = \"gate\"\n"),
        ("crates/gate/src/main.rs", "use engine::rules::apply_rules;\nfn main() { apply_rules(); }\n"),
    ]);
    // six commits that change intake and review together, two that change intake alone
    for i in 0..6 {
        put(
            &repo,
            "intake/main.py",
            &format!(
                "{}# {i}\n",
                fs::read_to_string(repo.join("intake/main.py")).unwrap()
            ),
        );
        put(
            &repo,
            "review/check.py",
            &format!(
                "{}# {i}\n",
                fs::read_to_string(repo.join("review/check.py")).unwrap()
            ),
        );
        commit(&repo, &format!("together {i}"));
    }
    for i in 0..2 {
        put(
            &repo,
            "intake/main.py",
            &format!(
                "{}# solo {i}\n",
                fs::read_to_string(repo.join("intake/main.py")).unwrap()
            ),
        );
        commit(&repo, &format!("solo {i}"));
    }
    (tmp, repo)
}

fn id_of(g: &plumb::gather::Gathered, path: &str) -> String {
    g.runnables
        .iter()
        .find(|r| r.path == path)
        .unwrap_or_else(|| panic!("{path}"))
        .id
        .clone()
}

fn built_two(out: &std::path::Path, g: &plumb::gather::Gathered) -> Built {
    let answer = json!({
        "x": unknown("?"), "p": unknown("?"), "q": unknown("?"),
        "parts": [
            part("Intake", cited("Takes in.", "intake/main.py", 4, "if __name__ =="), unknown("-"), unknown("-"), &[&id_of(g, "intake/main.py")]),
            part("Review", cited("Checks.", "review/main.py", 1, "if __name__ =="), unknown("-"), unknown("-"), &[&id_of(g, "review/main.py")]),
            part("Gate", cited("Gates.", "crates/gate/src/main.rs", 1, "use engine::rules::apply_rules;"), unknown("-"), unknown("-"), &[]),
            part("Engine", cited("Applies rules.", "crates/engine/src/rules.rs", 1, "pub fn apply_rules() {}"), unknown("-"), unknown("-"), &[]),
        ],
        "does_not_add_up": [], "questions": []
    });
    propose::plan(out, &config())
        .unwrap()
        .run(&Fake::new(answer), 1.0)
        .unwrap()
}

#[test]
fn computed_relations_find_the_known_imports_changes_and_names() {
    let (tmp, repo) = two_part_repo();
    let out = tmp.path().join("out");
    let (_, m, g) = gather_into(&repo, &out, config()).unwrap();
    let built = built_two(&out, &g);
    let c = relate::compute(&out, &m, &g, &built, 5).unwrap();

    let owned = |n: &str| c.parts.iter().find(|p| p.name == n).unwrap().files.clone();
    assert!(owned("Intake").contains(&"intake/main.py".to_string()));
    assert!(
        owned("Review").contains(&"review/check.py".to_string()),
        "a sibling file follows its folder"
    );

    let imp = |a: &str, b: &str| c.imports.iter().find(|i| i.from == a && i.to == b);
    let py = imp("Intake", "Review").expect("python import");
    assert_eq!(
        (py.edges, py.examples[0].path.as_str(), py.examples[0].line),
        (1, "intake/main.py", 1)
    );
    let rs = imp("Gate", "Engine").expect("rust import");
    assert_eq!(
        (rs.examples[0].path.as_str(), rs.examples[0].target.as_str()),
        ("crates/gate/src/main.rs", "crates/engine/src/rules.rs")
    );
    assert!(imp("Review", "Intake").is_none());

    let co = c
        .cochange
        .iter()
        .find(|r| r.a == "Intake" && r.b == "Review")
        .expect("co-change");
    // the first commit touched both as well
    assert_eq!((co.commits, co.a_commits, co.b_commits), (7, 9, 7));
    let strict = relate::compute(&out, &m, &g, &built, 8).unwrap();
    assert!(
        strict.cochange.is_empty(),
        "below the threshold nothing is shown"
    );

    let sh = c
        .shared_names
        .iter()
        .find(|s| s.a == "Intake" && s.b == "Review")
        .expect("shared");
    assert_eq!(sh.names[0].name, "QUEUE_URL");
    assert_eq!(
        (sh.names[0].a.path.as_str(), sh.names[0].a.line),
        ("intake/main.py", 3)
    );

    let ranked = c.ranking.iter().find(|r| r.part == "Review").unwrap();
    let d = ranked
        .defs
        .iter()
        .find(|d| d.name == "check_everything")
        .unwrap();
    assert_eq!(
        (d.path.as_str(), d.files, d.other_parts),
        ("review/check.py", 1, 1)
    );

    // saved, and loaded again
    assert_eq!(relate::Computed::load(&out).unwrap().cochange.len(), 0);
    assert!(fs::read_to_string(out.join("relations_computed.json"))
        .unwrap()
        .contains("check_everything"));
}

#[test]
fn bulk_commits_do_not_count_as_coupling() {
    let (tmp, repo) = two_part_repo();
    for i in 0..8 {
        for n in 0..60 {
            put(&repo, &format!("misc/f{n}.txt"), &format!("{i}\n"));
        }
        put(
            &repo,
            "intake/main.py",
            &format!(
                "{}# bulk\n",
                fs::read_to_string(repo.join("intake/main.py")).unwrap()
            ),
        );
        put(
            &repo,
            "review/check.py",
            &format!(
                "{}# bulk\n",
                fs::read_to_string(repo.join("review/check.py")).unwrap()
            ),
        );
        commit(&repo, "bulk");
    }
    let out = tmp.path().join("out");
    let (_, m, g) = gather_into(&repo, &out, config()).unwrap();
    let built = built_two(&out, &g);
    let c = relate::compute(&out, &m, &g, &built, 5).unwrap();
    assert_eq!(c.skipped_commits, 8);
    assert_eq!(c.cochange[0].commits, 7);
}

// ---------- step 3 ----------

fn part_answer(prompt: &str) -> Value {
    let name = if prompt.contains("part \"Intake\"") {
        "Intake"
    } else {
        "Review"
    };
    let other = if name == "Intake" { "Review" } else { "Intake" };
    let (path, line, quote) = if name == "Intake" {
        (
            "intake/main.py",
            1,
            "from review.check import check_everything",
        )
    } else {
        ("review/check.py", 3, "def check_everything():")
    };
    json!({
        "steps": [
            {"verb": "take in", "nouns": ["orders"], "statement": cited(&format!("{name} takes in orders."), path, line, quote)},
            {"verb": "guess", "nouns": ["things"], "statement": cited("Made up.", path, line, "not in the file at all")},
            {"verb": "wait", "nouns": ["answer"], "statement": unknown("How long it waits is not written down.")}
        ],
        "relations": [
            {"to": other.to_lowercase(), "kind": "hands-over", "statement": cited("Hands orders over.", "intake/main.py", 1, "from review.check import check_everything")},
            {"to": "Nowhere", "kind": "shares", "statement": unknown("x")},
            {"to": name, "kind": "shares", "statement": unknown("self")}
        ]
    })
}

fn two_part_built() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    plumb::gather::Manifest,
    plumb::gather::Gathered,
    Built,
) {
    let (tmp, repo) = two_part_repo();
    let out = tmp.path().join("out");
    let (_, m, g) = gather_into(&repo, &out, config()).unwrap();
    let built = built_two(&out, &g);
    (tmp, out, m, g, built)
}

#[test]
fn step_three_checks_every_step_and_relation_and_reports_them() {
    let (_tmp, out, m, g, built) = two_part_built();
    let c = relate::compute(&out, &m, &g, &built, 5).unwrap();
    let model = Fake::by(|system, prompt| {
        if system.contains("as a whole") {
            json!({"relations": [
                {"from": "Intake", "to": "Gate", "kind": "comes-first", "statement": cited("Intake runs before the gate.", "intake/main.py", 1, "from review.check import check_everything")},
                {"from": "Intake", "to": "Gate", "kind": "covers-for", "statement": inferred_empty("No citation.")}
            ]})
        } else {
            part_answer(prompt)
        }
    });
    let plan = propose::plan(&out, &config()).unwrap();
    let done = steps::run(
        &plan,
        &built,
        &c,
        &model,
        &Options {
            max_usd: 10.0,
            parallel: 3,
            effort: None,
        },
    )
    .unwrap();
    assert_eq!(done.calls, 5, "four parts and the whole");
    let intake = done.parts.iter().find(|p| p.part == "Intake").unwrap();
    assert_eq!(intake.state, "done");
    let kinds: Vec<_> = intake
        .steps
        .iter()
        .map(|s| s.statement.status.as_str())
        .collect();
    assert_eq!(
        kinds,
        ["inferred", "unknown"],
        "the step with a false quote is dropped"
    );
    assert_eq!(intake.relations.len(), 1);
    assert_eq!(
        (
            intake.relations[0].to.as_str(),
            intake.relations[0].kind.as_str()
        ),
        ("Review", "hands-over")
    );
    assert_eq!(done.cross.len(), 1);
    assert!(done.dropped.len() >= 5 && !done.bad_citations.is_empty());
    // each call gets a share of the one cap
    for (system, _, workdir, share) in model.seen.lock().unwrap().iter() {
        let limit = if system.contains("as a whole") {
            10.0
        } else {
            3.0
        };
        assert!(workdir.ends_with("snapshot") && *share <= limit, "{share}");
    }
    // the prompt carries the part's statement and computed signals
    let seen = model.seen.lock().unwrap();
    let prompt = &seen
        .iter()
        .find(|s| s.1.contains("part \"Intake\""))
        .unwrap()
        .1;
    assert!(
        prompt.contains("imports: Intake -> Review") && prompt.contains("Takes in."),
        "{prompt}"
    );
    drop(seen);

    let text = md(&out);
    assert!(
        text.contains("**How it works.**")
            && text.contains("1. Intake takes in orders. *(inferred)* `intake/main.py:1`"),
        "{text}"
    );
    assert!(text.contains("hands-over **Review**"));
    assert!(
        text.contains("## Relations across parts")
            && text.contains("**Intake** comes-first **Gate**")
    );
    assert!(text.contains("*(computed, no model)*"));
    assert!(text.contains("imports: Intake to Review, 1 edges"));
    assert!(text.lines().all(|l| !l.contains('|')), "no tables");
    assert!(text.contains("**Runs** *(inferred grouping)*: 1 in all: command intake/main.py. Full list in the appendix."), "{text}");
}

#[test]
fn the_shared_budget_stops_further_calls_and_says_so() {
    let (_tmp, out, m, g, built) = two_part_built();
    let c = relate::compute(&out, &m, &g, &built, 5).unwrap();
    let model = Fake::by(|system, prompt| {
        if system.contains("as a whole") {
            json!({"relations": []})
        } else {
            part_answer(prompt)
        }
    });
    let plan = propose::plan(&out, &config()).unwrap();
    // each call costs 0.5; the cap is 1.0; one at a time
    let done = steps::run(
        &plan,
        &built,
        &c,
        &model,
        &Options {
            max_usd: 1.0,
            parallel: 1,
            effort: None,
        },
    )
    .unwrap();
    assert_eq!(done.calls, 2);
    assert!(done.spent_usd >= 1.0 - 1e-9);
    let states: Vec<_> = done.parts.iter().map(|p| p.state.as_str()).collect();
    assert_eq!(states, ["done", "done", "skipped", "skipped"]);
    assert!(done
        .stopped
        .as_ref()
        .unwrap()
        .contains("stopped before call 3"));
    assert!(done.cross_note.contains("not asked"));
    assert!(
        model.seen.lock().unwrap().iter().all(|s| s.3 < 1.0),
        "no call is given the whole cap"
    );
    let text = md(&out);
    assert!(
        text.contains("stopped before call 3") && text.contains("Not explained"),
        "{text}"
    );
}

#[test]
fn the_budget_hands_out_shares_of_what_is_left() {
    let b = Budget::new(1.0);
    let (i, share) = b.take(4, 1).unwrap();
    assert_eq!(i, 0);
    assert!((share - 0.2).abs() < 1e-9);
    b.done(share, Some(0.9));
    // 0.1 left for 4 more calls: 0.025 each, under the smallest call allowed
    assert!(b.take(4, 1).is_none());
    assert!(b.stopped().unwrap().contains("stopped before call 2 of 5"));
    assert!(b.take(4, 1).is_none(), "stays stopped");
    assert!((b.spent() - 0.9).abs() < 1e-9);
}

#[test]
fn calls_run_a_few_at_a_time() {
    let live = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (_tmp, out, m, g, built) = two_part_built();
    let c = relate::compute(&out, &m, &g, &built, 5).unwrap();
    let (l, p) = (live.clone(), peak.clone());
    let model = Fake::by(move |system, prompt| {
        use std::sync::atomic::Ordering::SeqCst;
        let now = l.fetch_add(1, SeqCst) + 1;
        p.fetch_max(now, SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(80));
        l.fetch_sub(1, SeqCst);
        if system.contains("as a whole") {
            json!({"relations": []})
        } else {
            part_answer(prompt)
        }
    });
    let plan = propose::plan(&out, &config()).unwrap();
    steps::run(
        &plan,
        &built,
        &c,
        &model,
        &Options {
            max_usd: 10.0,
            parallel: 9,
            effort: None,
        },
    )
    .unwrap();
    let peak = peak.load(std::sync::atomic::Ordering::SeqCst);
    assert!((2..=3).contains(&peak), "at most three at once, got {peak}");
}

// ---------- corrections and a second pass over the parts ----------

#[test]
fn corrections_survive_a_rerun_and_a_confirmed_part_is_never_lost() {
    let (_tmp, out, _m, g, first) = two_part_built();
    assert_eq!(first.parts.len(), 4);
    let known: Vec<String> = first.parts.iter().map(|p| p.name.clone()).collect();
    assert!(corrections::correct(&out, "No such part", Action::Confirm, &known).is_err());
    corrections::correct(&out, "gate", Action::Confirm, &known).unwrap();
    corrections::correct(&out, "  ENGINE ", Action::Reject, &known).unwrap();
    corrections::correct(
        &out,
        "Review",
        Action::Edit("Checks each order by hand.".into()),
        &known,
    )
    .unwrap();
    let saved = Corrections::load(&out).unwrap();
    assert!(saved.confirmed("Gate") && saved.rejected("Engine") && !saved.confirmed("Engine"));

    // The second pass proposes only Intake and a new part, and sees the first.
    let answer = json!({
        "x": unknown("?"), "p": unknown("?"), "q": unknown("?"),
        "parts": [
            part("Intake", cited("Takes in.", "intake/main.py", 4, "if __name__ =="), unknown("-"), unknown("-"), &[&id_of(&g, "intake/main.py")]),
            part("Engine", cited("Applies rules.", "crates/engine/src/rules.rs", 1, "pub fn apply_rules() {}"), unknown("-"), unknown("-"), &[]),
            part("Secrets", cited("Holds the queue address.", "review/check.py", 2, "Q = os.environ"), unknown("-"), unknown("-"), &[]),
        ],
        "does_not_add_up": [], "questions": []
    });
    let model = Fake::new(answer);
    let again = propose::plan(&out, &config())
        .unwrap()
        .run(&model, 1.0)
        .unwrap();
    let prompt = &model.seen.lock().unwrap()[0].1;
    assert!(
        prompt.contains("Parts proposed earlier")
            && prompt.contains("- Gate (code) CONFIRMED BY THE OWNER"),
        "{prompt}"
    );
    assert!(prompt.contains("Rules and guards declared"));
    let names: Vec<_> = again
        .parts
        .iter()
        .map(|p| (p.name.as_str(), p.confirmed, p.carried))
        .collect();
    assert!(names.contains(&("Intake", false, false)));
    assert!(
        names.contains(&("Gate", true, true)),
        "confirmed, not repeated, so kept: {names:?}"
    );
    assert!(
        names.contains(&("Secrets", false, false)),
        "a missed part is added"
    );
    assert!(!names.iter().any(|n| n.0 == "Engine"), "rejected stays out");
    assert!(
        !names.iter().any(|n| n.0 == "Review"),
        "an unconfirmed part the run did not repeat goes, and is listed"
    );
    assert!(again
        .dropped
        .iter()
        .any(|d| d.place == "Review" && d.reason.contains("did not repeat")));
    assert!(again
        .dropped
        .iter()
        .any(|d| d.place == "Engine" && d.reason.contains("rejected")));

    let text = md(&out);
    assert!(
        text.contains("Gate (code, confirmed, kept from an earlier run)"),
        "{text}"
    );
    assert!(Corrections::load(&out)
        .unwrap()
        .part("Review")
        .unwrap()
        .edited
        .is_some());
    assert_eq!(corrections::key("  Two   Words "), "two words");
}
