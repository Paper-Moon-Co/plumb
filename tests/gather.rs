mod common;

use std::fs;

use common::*;

fn exported(m: &plumb::gather::Manifest) -> Vec<&str> {
    m.files.iter().map(|f| f.path.as_str()).collect()
}

fn reason<'a>(m: &'a plumb::gather::Manifest, path: &str) -> &'a str {
    &m.excluded
        .iter()
        .find(|e| e.path == path)
        .unwrap_or_else(|| panic!("{path} not excluded"))
        .reason
}

#[test]
fn reads_the_commit_not_the_working_tree_and_writes_nothing_to_the_repo() {
    let (tmp, repo) = repo(&[("README.md", "# Shop\nSells things to people.\n")]);
    put(&repo, "README.md", "UNCOMMITTED\n");
    put(&repo, "untracked.md", "UNTRACKED\n");
    let before = git(&repo, &["status", "--porcelain"]);
    let (out, m, _) = gather_into(&repo, &tmp.path().join("out"), config()).unwrap();
    assert_eq!(exported(&m), ["README.md", "_plumb/history.txt"]);
    let text = fs::read_to_string(out.join("snapshot/README.md")).unwrap();
    assert!(text.contains("Sells things") && !text.contains("UNCOMMITTED"));
    assert_eq!(git(&repo, &["status", "--porcelain"]), before);
}

#[test]
fn excludes_and_masks_client_material_and_keeps_line_numbers() {
    let few = "one Acme Corp\ntwo\nthree globex\n";
    let many = "quux\nQUUX-1\nAcme-Corp\nacme_corp\nGlobexian\n";
    let (tmp, repo) = repo(&[
        ("tenants/a/x.py", "x = 1\n"),
        ("notes/acmecorp-plan.md", "nothing\n"),
        ("src/quux_sync.py", "x = 1\n"),
        ("many.md", many),
        ("few.md", few),
        ("app.py", "# for Acme\n# Corp and QUUX-12, not protocol or stock\nWHO = 'bob@acme.example'\ndef run():\n    pass\n"),
        ("deploy/.env.example", "A=1\n"),
        ("key.pem", "x\n"),
        ("blob.bin", "a\0b"),
    ]);
    std::os::unix::fs::symlink("/etc/passwd", repo.join("link")).unwrap();
    commit(&repo, "add link");
    let (out, m, g) = gather_into(&repo, &tmp.path().join("out"), config()).unwrap();

    assert_eq!(exported(&m), ["app.py", "few.md", "_plumb/history.txt"]);
    assert!(reason(&m, "tenants/a/x.py").contains("glob"));
    assert!(reason(&m, "deploy/.env.example").contains("glob"));
    assert_eq!(reason(&m, "notes/acmecorp-plan.md"), "path names a client");
    assert_eq!(reason(&m, "src/quux_sync.py"), "path names a client");
    assert_eq!(
        reason(&m, "many.md"),
        "document with 5 lines naming a client"
    );
    assert_eq!(reason(&m, "key.pem"), "secret file");
    assert_eq!(reason(&m, "blob.bin"), "not a text file");
    assert_eq!(reason(&m, "link"), "symbolic link");

    let few_out = fs::read_to_string(out.join("snapshot/few.md")).unwrap();
    assert_eq!(few_out, "one [masked-client]\ntwo\nthree [masked-client]\n");
    let masker = plumb::mask::Masker::new(&config().client_terms).unwrap();
    assert_eq!(
        masker.mask("QUUXs quux_x quuxsin stock").0,
        "[masked-client] [masked-client]_x quuxsin stock"
    );
    let app = fs::read_to_string(out.join("snapshot/app.py")).unwrap();
    assert_eq!(app.lines().count(), 5);
    assert!(
        app.contains("# for [masked-client]\n and [masked-client]12, not protocol or stock"),
        "{app}"
    );
    assert!(app.contains("WHO = '[masked-email]'"));
    assert_eq!(m.masked.email, 1);
    assert_eq!(m.masked_by_file["few.md"].client, 2);
    assert_eq!(g.outline["app.py"], ["def run:4"]);
}

#[test]
fn masks_secrets() {
    let text = "a = 1\n-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----\n\
password = \"hunter2hunter2\"\nAPI_TOKEN=abcdefabcdef1234567\nurl = https://u:sup3rsecret@host/x\n\
k = 'AKIAABCDEFGHIJKLMNOP'\ntoken = get_token()\nlast\n";
    let (tmp, repo) = repo(&[("c.sh", text)]);
    let (out, m, _) = gather_into(&repo, &tmp.path().join("out"), config()).unwrap();
    let masked = fs::read_to_string(out.join("snapshot/c.sh")).unwrap();
    for secret in ["MIIabc", "hunter2", "abcdefabcdef", "sup3rsecret", "AKIA"] {
        assert!(!masked.contains(secret), "{secret} survived: {masked}");
    }
    assert!(masked.contains("token = get_token()"));
    assert_eq!(masked.lines().count(), text.lines().count());
    assert_eq!(masked.lines().nth(9), Some("last"));
    assert_eq!(m.masked.secret, 5);
}

#[test]
fn history_is_masked_and_commits_about_excluded_material_are_left_out() {
    let (tmp, repo) = repo(&[("README.md", "# Shop\n")]);
    put(&repo, "tenants/a.yml", "a: 1\n");
    commit(&repo, "SECRETPLAN for the tenant");
    put(&repo, "tenants/a.yml", "a: 2\n");
    put(&repo, "b.py", "b = 1\n");
    commit(&repo, "MIXED work for Globex");
    put(&repo, "c.py", "c = 1\n");
    commit(&repo, "Fix QUUX-9 for Acme Corp, ask jo@x.example");
    let (out, _, g) = gather_into(&repo, &tmp.path().join("out"), config()).unwrap();
    let log = fs::read_to_string(out.join("snapshot/_plumb/history.txt")).unwrap();
    assert!(
        log.contains("Fix [masked-client]9 for [masked-client], ask [masked-email]"),
        "{log}"
    );
    assert!(
        !log.contains("SECRETPLAN") && !log.contains("MIXED"),
        "{log}"
    );
    assert!(!log.contains("Test"), "authors are not read: {log}");
    assert_eq!(
        (g.history.commits, g.history.shown, g.history.omitted),
        (4, 2, 2)
    );
    let all = fs::read_to_string(out.join("gather.json"))
        .unwrap()
        .to_lowercase();
    assert!(
        !all.contains("globex") && !all.contains("acme") && !all.contains("quux"),
        "{all}"
    );
}

#[test]
fn finds_things_that_run() {
    let (tmp, repo) = repo(&[
        ("pyproject.toml", "[project.scripts]\nshop = \"shop:main\"\n"),
        ("jobs/nightly.yaml", "apiVersion: batch/v1\nkind: CronJob\nmetadata:\n  name: nightly\n---\nkind: Deployment\nmetadata:\n  name: web\n"),
        ("compose.yaml", "services:\n  db:\n    image: x\n  api:\n    image: y\nvolumes:\n  v:\n"),
        ("tool.py", "def main():\n    pass\nif __name__ == \"__main__\":\n    main()\n"),
        ("rs/src/main.rs", "fn main() {}\n"),
        ("k/cron.json", "{\"apiVersion\": \"batch/v1\", \"kind\": \"CronJob\", \"metadata\": {\"name\": \"nightly\"}}\n"),
        ("k/patch-cron.json", "{\"apiVersion\": \"batch/v1\", \"kind\": \"CronJob\", \"metadata\": {\"name\": \"other\"}}\n"),
        ("k/sweep.json", "{\"apiVersion\": \"batch/v1\", \"kind\": \"CronJob\", \"metadata\": {\"name\": \"sweep\"}}\n"),
        ("tests/test_x.py", "if __name__ == \"__main__\":\n    pass\n"),
    ]);
    let (_, _, g) = gather_into(&repo, &tmp.path().join("out"), config()).unwrap();
    let found: Vec<String> = g
        .runnables
        .iter()
        .map(|r| format!("{} {}", r.kind, r.name))
        .collect();
    assert_eq!(
        found,
        [
            "service db",
            "service api",
            "scheduled job CronJob nightly",
            "service Deployment web",
            "scheduled job CronJob sweep",
            "command shop",
            "command rs/src",
            "command tool.py",
        ]
    );
}

#[test]
fn will_not_write_inside_the_repository_or_over_someone_elses_folder() {
    let (tmp, repo) = repo(&[("README.md", "# Shop\n")]);
    for out in [
        repo.join("out"),
        repo.join(".git/out"),
        tmp.path().to_path_buf(),
    ] {
        let err = gather_into(&repo, &out, config()).unwrap_err();
        assert!(err.contains("overlaps"), "{err}");
    }
    std::os::unix::fs::symlink(&repo, tmp.path().join("way-in")).unwrap();
    assert!(gather_into(&repo, &tmp.path().join("way-in/out"), config()).is_err());
    assert!(!repo.join("out").exists() && !repo.join(".git/out").exists());

    let theirs = tmp.path().join("theirs");
    put(&theirs, "snapshot/keep.txt", "mine\n");
    assert!(gather_into(&repo, &theirs, config())
        .unwrap_err()
        .contains("not empty"));
    assert!(theirs.join("snapshot/keep.txt").exists());

    // plumb's own folder can be gathered into again
    let out = tmp.path().join("out");
    gather_into(&repo, &out, config()).unwrap();
    gather_into(&repo, &out, config()).unwrap();
}

#[test]
fn does_not_run_programs_named_by_the_repository_config() {
    let (tmp, repo) = repo(&[
        ("a.txt", "a\n"),
        (".gitattributes", "*.txt diff=x filter=x\n"),
    ]);
    let flag = tmp.path().join("ran");
    let script = format!("touch {}", flag.display());
    for key in [
        "diff.x.textconv",
        "filter.x.smudge",
        "core.fsmonitor",
        "gpg.program",
    ] {
        git(&repo, &["config", key, &script]);
    }
    git(&repo, &["config", "log.showSignature", "true"]);
    gather_into(&repo, &tmp.path().join("out"), config()).unwrap();
    assert!(!flag.exists());
}
