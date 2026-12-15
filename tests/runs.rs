use plumb::propose::resolve_run;
use plumb::runnables::Runnable;

fn thing(id: &str, name: &str, path: &str, line: usize) -> Runnable {
    let mut r: Runnable = serde_json::from_value(serde_json::json!({
        "id": id, "kind": "command", "name": name, "path": path, "line": line
    }))
    .unwrap();
    r.id = id.into();
    r
}

#[test]
fn an_entry_names_a_thing_by_id_or_by_its_listed_line() {
    let all = [
        thing("R1", "intake", "a.yaml", 5),
        thing("R2", "one", "b.py", 1),
        thing("R3", "two", "b.py", 1),
    ];
    for (entry, want) in [
        ("R2", Some("R2")),
        ("R2 command: one (b.py:1)", Some("R2")),
        ("CronJob intake (a.yaml:5)", Some("R1")),
        ("two (b.py:1)", Some("R3")),
        ("other (b.py:1)", None),
        ("intake (a.yaml:6)", None),
        ("R9", None),
    ] {
        assert_eq!(resolve_run(entry, &all).as_deref(), want, "{entry}");
    }
}
