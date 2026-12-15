//! Relations between parts that are computed, never asked of a model: who
//! imports whom, what changes together in git, which names two parts share,
//! and which definitions the rest of the code leans on. Bounded and offline.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::cite::Snapshot;
use crate::gather::{read_json, write_json, Gathered, Manifest};
use crate::propose::Built;
use crate::runnables::is_test;
use crate::{git, Result};

pub const FILE: &str = "relations_computed.json";
/// Commits touching more files than this are bulk edits, not coupling.
pub const MAX_CHANGESET: usize = 50;
/// Pairs of parts changed together in fewer commits than this are not shown.
pub const MIN_COCHANGE: usize = 5;
const MAX_PARSE: usize = 400_000;
const MAX_OWNERS: usize = 3;

pub const METHOD: &str = "Each part owns the files of the things placed in it (runs and guards) and the code files its statements cite. Any other file belongs to the part whose owned file shares the longest folder prefix with it; a file tied between more than three parts is left unowned, and a file tied between two or three is shared and left out of the counts below. Imports are read with tree-sitter for Python and Rust, and resolved to a file only when the target is unambiguous. Co-change counts commits that touch files of both parts, skipping commits over 50 files. Shared names are environment-variable-like names and manifest references that appear in files of two to four parts. Ranking counts the other files that mention a definition's name.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct At {
    pub path: String,
    pub line: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PartFiles {
    pub name: String,
    pub files: Vec<String>,
    /// Commits touching its files, and its most changed files.
    pub commits: usize,
    pub hot: Vec<(String, usize)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ImportRel {
    pub from: String,
    pub to: String,
    pub edges: usize,
    pub examples: Vec<Example>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Example {
    pub path: String,
    pub line: usize,
    pub target: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CoChange {
    pub a: String,
    pub b: String,
    pub commits: usize,
    pub a_commits: usize,
    pub b_commits: usize,
    /// Percent: shared commits over the mean of the two parts' commits.
    pub degree: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Shared {
    pub a: String,
    pub b: String,
    pub count: usize,
    pub names: Vec<SharedName>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SharedName {
    pub name: String,
    pub a: At,
    pub b: At,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Def {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
    /// Other files that mention the name, and how many belong to other parts.
    pub files: usize,
    pub other_parts: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Ranked {
    pub part: String,
    pub defs: Vec<Def>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Computed {
    pub method: String,
    pub commit: String,
    pub min_cochange: usize,
    pub unowned_files: usize,
    pub shared_files: usize,
    pub skipped_commits: usize,
    pub notes: Vec<String>,
    pub parts: Vec<PartFiles>,
    pub imports: Vec<ImportRel>,
    pub cochange: Vec<CoChange>,
    pub shared_names: Vec<Shared>,
    pub ranking: Vec<Ranked>,
}

impl Computed {
    pub fn load(dir: &Path) -> Result<Computed> {
        read_json(&dir.join(FILE))
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        write_json(&dir.join(FILE), self)
    }
}

fn ext(path: &str) -> &str {
    path.rsplit('/')
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .map_or("", |(_, e)| e)
}

fn is_doc(path: &str) -> bool {
    matches!(
        ext(path),
        "md" | "markdown" | "txt" | "rst" | "adoc" | "org"
    )
}

fn is_code(path: &str) -> bool {
    matches!(ext(path), "py" | "rs") && !is_test(path)
}

fn dir_parts(path: &str) -> Vec<&str> {
    let mut v: Vec<&str> = path.split('/').collect();
    v.pop();
    v
}

/// For each part, the files it owns, and for each file its owners.
/// Returns (per part files, owners by file index) over `paths`.
pub fn own_files(
    paths: &[String],
    anchors: &[(usize, String)],
    parts: usize,
) -> (Vec<Vec<String>>, HashMap<String, Vec<usize>>) {
    let anchor_dirs: Vec<(usize, &str, Vec<&str>)> = anchors
        .iter()
        .map(|(p, a)| (*p, a.as_str(), dir_parts(a)))
        .collect();
    let mut owned: Vec<Vec<String>> = vec![vec![]; parts];
    let mut owners_by_file = HashMap::new();
    for f in paths {
        let fd = dir_parts(f);
        let mut best = 0usize;
        let mut owners: BTreeSet<usize> = BTreeSet::new();
        for (p, a, ad) in &anchor_dirs {
            let score = if a == f {
                1000
            } else {
                let n = fd.iter().zip(ad).take_while(|(x, y)| x == y).count();
                if n == 0 {
                    continue;
                }
                n * 2 + usize::from(n == ad.len())
            };
            if score > best {
                best = score;
                owners.clear();
            }
            if score == best {
                owners.insert(*p);
            }
        }
        if best == 0 || owners.len() > MAX_OWNERS {
            continue;
        }
        let owners: Vec<usize> = owners.into_iter().collect();
        if owners.len() == 1 {
            owned[owners[0]].push(f.clone());
        }
        owners_by_file.insert(f.clone(), owners);
    }
    (owned, owners_by_file)
}

/// The part that alone owns `path`.
fn sole(owners: &HashMap<String, Vec<usize>>, path: &str) -> Option<usize> {
    match owners.get(path).map(Vec::as_slice) {
        Some([only]) => Some(*only),
        _ => None,
    }
}

// ---------- imports ----------

struct Edge {
    from: String,
    to: String,
    line: usize,
}

fn nodes_of_kind<'t>(root: Node<'t>, kinds: &[&str]) -> Vec<Node<'t>> {
    let mut found = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if kinds.contains(&n.kind()) {
            found.push(n);
            continue;
        }
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor));
    }
    found.sort_by_key(|n| n.start_byte());
    found
}

struct PyIndex {
    by_module: HashMap<String, Vec<String>>,
    files: HashSet<String>,
}

impl PyIndex {
    fn new(paths: &[&String]) -> PyIndex {
        let mut by_module: HashMap<String, Vec<String>> = HashMap::new();
        for p in paths.iter().filter(|p| p.ends_with(".py")) {
            let stem = p.trim_end_matches(".py");
            let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
            let segs: Vec<&str> = stem.split('/').collect();
            for i in 0..segs.len() {
                by_module
                    .entry(segs[i..].join("."))
                    .or_default()
                    .push((*p).clone());
            }
        }
        PyIndex {
            by_module,
            files: paths.iter().map(|p| (*p).clone()).collect(),
        }
    }

    fn absolute(&self, module: &str, importer: &str) -> Option<String> {
        let found = self.by_module.get(module)?;
        if let [only] = found.as_slice() {
            return Some(only.clone());
        }
        let top = importer.split('/').next();
        let near: Vec<_> = found
            .iter()
            .filter(|f| f.split('/').next() == top)
            .collect();
        match near.as_slice() {
            [only] => Some((*only).clone()),
            _ => None,
        }
    }

    fn relative(&self, dots: usize, module: &str, importer: &str) -> Option<String> {
        let mut base = dir_parts(importer);
        for _ in 1..dots {
            base.pop()?;
        }
        let mut stem = base.join("/");
        for seg in module.split('.').filter(|s| !s.is_empty()) {
            if !stem.is_empty() {
                stem.push('/');
            }
            stem.push_str(seg);
        }
        let file = format!("{stem}.py");
        let init = if stem.is_empty() {
            "__init__.py".to_string()
        } else {
            format!("{stem}/__init__.py")
        };
        [file, init].into_iter().find(|f| self.files.contains(f))
    }
}

fn python_edges(path: &str, text: &str, index: &PyIndex, out: &mut Vec<Edge>) {
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .is_err()
    {
        return;
    }
    let Some(tree) = parser.parse(text, None) else {
        return;
    };
    let from_re = Regex::new(r"(?s)^from\s+(\.*)([\w.]*)\s+import\s+(.*)$").expect("fixed");
    for n in nodes_of_kind(
        tree.root_node(),
        &["import_statement", "import_from_statement"],
    ) {
        let src = n.utf8_text(text.as_bytes()).unwrap_or("");
        let line = n.start_position().row + 1;
        let mut push = |to: Option<String>| {
            if let Some(to) = to.filter(|t| t != path) {
                out.push(Edge {
                    from: path.into(),
                    to,
                    line,
                });
            }
        };
        if n.kind() == "import_statement" {
            for item in src.trim_start_matches("import").split(',') {
                let module = item.split_whitespace().next().unwrap_or("");
                push(index.absolute(module, path));
            }
        } else if let Some(c) = from_re.captures(src) {
            let (dots, module) = (c[1].len(), c[2].to_string());
            let names: Vec<String> = c[3]
                .replace(['(', ')'], " ")
                .split(',')
                .filter_map(|s| s.split_whitespace().next().map(String::from))
                .filter(|s| s != "*")
                .collect();
            let resolve = |m: &str| {
                if dots > 0 {
                    index.relative(dots, m, path)
                } else {
                    index.absolute(m, path)
                }
            };
            let mut any = false;
            for name in &names {
                let sub = if module.is_empty() {
                    name.clone()
                } else {
                    format!("{module}.{name}")
                };
                if let Some(t) = resolve(&sub) {
                    any = true;
                    push(Some(t));
                }
            }
            if !any && !module.is_empty() {
                push(resolve(&module));
            }
        }
    }
}

struct RustCrates {
    /// crate name -> its src folder
    by_name: HashMap<String, String>,
    files: HashSet<String>,
}

impl RustCrates {
    fn new(paths: &[&String], snapshot: &Snapshot) -> RustCrates {
        let mut by_name = HashMap::new();
        for p in paths.iter().filter(|p| p.ends_with("Cargo.toml")) {
            let Ok(text) = snapshot.read(p) else { continue };
            let Ok(t) = text.parse::<toml::Table>() else {
                continue;
            };
            let name = t
                .get("lib")
                .and_then(|l| l.get("name"))
                .or_else(|| t.get("package").and_then(|p| p.get("name")))
                .and_then(|n| n.as_str());
            if let Some(name) = name {
                let dir = p.trim_end_matches("Cargo.toml").trim_end_matches('/');
                let src = if dir.is_empty() {
                    "src".to_string()
                } else {
                    format!("{dir}/src")
                };
                by_name.insert(name.replace('-', "_"), src);
            }
        }
        RustCrates {
            by_name,
            files: paths.iter().map(|p| (*p).clone()).collect(),
        }
    }

    fn root_of(&self, importer: &str) -> Option<String> {
        let idx = importer
            .rfind("src/")
            .filter(|i| *i == 0 || importer.as_bytes()[i - 1] == b'/')?;
        Some(format!("{}src", &importer[..idx]))
    }

    fn module_file(&self, root: &str, segs: &[String]) -> Option<String> {
        if segs.is_empty() {
            return ["lib.rs", "main.rs"]
                .iter()
                .map(|f| format!("{root}/{f}"))
                .find(|f| self.files.contains(f));
        }
        let base = format!("{root}/{}", segs.join("/"));
        [format!("{base}.rs"), format!("{base}/mod.rs")]
            .into_iter()
            .find(|f| self.files.contains(f))
    }

    /// The file a module path leads to, as deep as files exist.
    fn resolve(&self, importer: &str, root: &str, path: &str) -> Option<String> {
        let mut segs: Vec<&str> = path.split("::").map(str::trim).collect();
        let first = *segs.first()?;
        let rel = importer.strip_prefix(&format!("{root}/"))?;
        let mut here: Vec<String> = rel
            .trim_end_matches(".rs")
            .split('/')
            .map(String::from)
            .collect();
        if matches!(
            here.last().map(String::as_str),
            Some("mod" | "lib" | "main")
        ) {
            here.pop();
        }
        let (root, mut cur): (String, Vec<String>) = match first {
            "crate" => (root.into(), vec![]),
            "self" => (root.into(), here),
            "super" => {
                here.pop();
                (root.into(), here)
            }
            name => (self.by_name.get(name)?.clone(), vec![]),
        };
        segs.remove(0);
        // Further `super` segments climb again.
        let mut deepest = self.module_file(&root, &cur);
        for seg in segs {
            if seg == "super" {
                cur.pop();
                continue;
            }
            let mut next = cur.clone();
            next.push(seg.into());
            match self.module_file(&root, &next) {
                Some(f) => {
                    deepest = Some(f);
                    cur = next;
                }
                None => break,
            }
        }
        deepest
    }
}

fn rust_edges(path: &str, text: &str, crates: &RustCrates, out: &mut Vec<Edge>) {
    let Some(root) = crates.root_of(path) else {
        return;
    };
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .is_err()
    {
        return;
    }
    let Some(tree) = parser.parse(text, None) else {
        return;
    };
    let use_re = Regex::new(r"^use\s+(?:pub(?:\([^)]*\))?\s+)?(.*?);?$").expect("fixed");
    let mut seen = HashSet::new();
    for n in nodes_of_kind(tree.root_node(), &["use_declaration", "mod_item"]) {
        let src = n.utf8_text(text.as_bytes()).unwrap_or("");
        let line = n.start_position().row + 1;
        let flat = src.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut targets = Vec::new();
        if n.kind() == "mod_item" {
            // `mod x;` declares a child file
            if let Some(name) = flat
                .strip_suffix(';')
                .and_then(|s| s.split_whitespace().last())
            {
                targets.push(crates.resolve(path, &root, &format!("self::{name}")));
            }
        } else if let Some(c) = use_re.captures(&flat) {
            let body = c[1].to_string();
            match body.split_once('{') {
                None => targets.push(crates.resolve(path, &root, &strip_alias(&body))),
                Some((prefix, inner)) => {
                    let prefix = prefix.trim().trim_end_matches("::");
                    let inner = inner.trim_end_matches('}');
                    let mut depth = 0;
                    let mut item = String::new();
                    let mut items = Vec::new();
                    for ch in inner.chars() {
                        match ch {
                            '{' => depth += 1,
                            '}' => depth -= 1,
                            ',' if depth == 0 => {
                                items.push(std::mem::take(&mut item));
                                continue;
                            }
                            _ => {}
                        }
                        item.push(ch);
                    }
                    items.push(item);
                    let mut any = false;
                    for it in items {
                        let it = strip_alias(it.split('{').next().unwrap_or("").trim());
                        let it = it.trim_end_matches("::");
                        if it.is_empty() || it == "self" {
                            continue;
                        }
                        let deeper = crates.resolve(path, &root, &format!("{prefix}::{it}"));
                        let base = crates.resolve(path, &root, prefix);
                        if deeper.is_some() && deeper != base {
                            any = true;
                            targets.push(deeper);
                        }
                    }
                    if !any {
                        targets.push(crates.resolve(path, &root, prefix));
                    }
                }
            }
        }
        for to in targets.into_iter().flatten() {
            if to != path && seen.insert((to.clone(), line)) {
                out.push(Edge {
                    from: path.into(),
                    to,
                    line,
                });
            }
        }
    }
}

fn strip_alias(s: &str) -> String {
    s.split(" as ").next().unwrap_or("").trim().to_string()
}

// ---------- the rest ----------

fn outline_defs(g: &Gathered, path: &str) -> Vec<(String, String, usize)> {
    g.outline
        .get(path)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let item = item.trim();
            let (kind, rest) = item.split_once(' ')?;
            let (name, line) = rest.rsplit_once(':')?;
            Some((kind.to_string(), name.to_string(), line.parse().ok()?))
        })
        .collect()
}

const COMMON: [&str; 24] = [
    "main", "new", "run", "test", "tests", "default", "build", "load", "save", "read", "write",
    "start", "stop", "close", "open", "setup", "config", "parse", "name", "list", "data", "init",
    "handler", "get_all",
];

/// A plain lower-case word like `split` is mentioned everywhere for other
/// reasons; only names that look like a chosen identifier are ranked.
fn distinctive(name: &str) -> bool {
    name.contains('_') || name.chars().any(|c| c.is_uppercase()) || name.len() >= 10
}

fn short(path: &str, line: usize) -> At {
    At {
        path: path.into(),
        line,
    }
}

/// Where each part's files are, as far as the evidence reaches.
pub fn part_files(
    g: &Gathered,
    m: &Manifest,
    parts: &[crate::propose::Part],
) -> (Vec<Vec<String>>, HashMap<String, Vec<usize>>) {
    let candidates: Vec<String> = m
        .files
        .iter()
        .map(|f| f.path.clone())
        .filter(|p| !p.starts_with("_plumb/") && !is_doc(p))
        .collect();
    let mut anchors: Vec<(usize, String)> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        for id in &part.runs {
            if let Some(r) = g.runnables.iter().find(|r| &r.id == id) {
                anchors.push((i, r.path.clone()));
            }
        }
        for id in &part.guards {
            if let Some(r) = g.guards.iter().find(|r| &r.id == id) {
                anchors.push((i, r.path.clone()));
            }
        }
        for s in [&part.does, &part.problem, &part.why] {
            for c in &s.citations {
                if !is_doc(&c.path) && !is_test(&c.path) {
                    anchors.push((i, c.path.clone()));
                }
            }
        }
    }
    anchors.retain(|(_, p)| !is_test(p));
    own_files(&candidates, &anchors, parts.len())
}

pub fn compute(
    out: &Path,
    manifest: &Manifest,
    g: &Gathered,
    built: &Built,
    min_cochange: usize,
) -> Result<Computed> {
    let parts = &built.parts;
    let names: Vec<String> = parts.iter().map(|p| p.name.clone()).collect();
    let (owned, owners) = part_files(g, manifest, parts);
    let snapshot = Snapshot::new(out, manifest);
    let mut notes = Vec::new();

    // imports
    let code: Vec<&String> = manifest
        .files
        .iter()
        .map(|f| &f.path)
        .filter(|p| is_code(p) || p.ends_with("Cargo.toml"))
        .collect();
    let py = PyIndex::new(
        &code
            .iter()
            .copied()
            .filter(|p| is_code(p))
            .collect::<Vec<_>>(),
    );
    let rs = RustCrates::new(&code, &snapshot);
    let mut edges = Vec::new();
    for p in code.iter().filter(|p| is_code(p)) {
        let Ok(text) = snapshot.read(p) else { continue };
        if text.len() > MAX_PARSE {
            notes.push(format!("{p} was too large to read for imports"));
            continue;
        }
        if p.ends_with(".py") {
            python_edges(p, &text, &py, &mut edges);
        } else {
            rust_edges(p, &text, &rs, &mut edges);
        }
    }
    let mut imports: BTreeMap<(usize, usize), ImportRel> = BTreeMap::new();
    for e in &edges {
        let (Some(a), Some(b)) = (sole(&owners, &e.from), sole(&owners, &e.to)) else {
            continue;
        };
        if a == b {
            continue;
        }
        let rel = imports.entry((a, b)).or_insert_with(|| ImportRel {
            from: names[a].clone(),
            to: names[b].clone(),
            edges: 0,
            examples: vec![],
        });
        rel.edges += 1;
        if rel.examples.len() < 3 {
            rel.examples.push(Example {
                path: e.from.clone(),
                line: e.line,
                target: e.to.clone(),
            });
        }
    }
    let mut imports: Vec<ImportRel> = imports.into_values().collect();
    imports.sort_by(|x, y| y.edges.cmp(&x.edges).then(x.from.cmp(&y.from)));

    // co-change
    let mut commits_of = vec![0usize; parts.len()];
    let mut file_commits: HashMap<&str, usize> = HashMap::new();
    let mut pairs: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut skipped = 0;
    match git::log(Path::new(&manifest.repo), &manifest.commit) {
        Ok(log) => {
            for c in &log {
                if c.paths.len() > MAX_CHANGESET {
                    skipped += 1;
                    continue;
                }
                let mut touched = BTreeSet::new();
                for p in &c.paths {
                    if let Some(i) = sole(&owners, p) {
                        touched.insert(i);
                        if let Some((k, _)) = owners.get_key_value(p.as_str()) {
                            *file_commits.entry(k.as_str()).or_default() += 1;
                        }
                    }
                }
                for &i in &touched {
                    commits_of[i] += 1;
                }
                let v: Vec<_> = touched.into_iter().collect();
                for (x, a) in v.iter().enumerate() {
                    for b in &v[x + 1..] {
                        *pairs.entry((*a, *b)).or_default() += 1;
                    }
                }
            }
        }
        Err(e) => notes.push(format!("git history was not read: {e}")),
    }
    let mut cochange: Vec<CoChange> = pairs
        .into_iter()
        .filter(|(_, n)| *n >= min_cochange)
        .map(|((a, b), n)| CoChange {
            a: names[a].clone(),
            b: names[b].clone(),
            commits: n,
            a_commits: commits_of[a],
            b_commits: commits_of[b],
            degree: n * 200 / (commits_of[a] + commits_of[b]).max(1),
        })
        .collect();
    cochange.sort_by(|x, y| y.commits.cmp(&x.commits).then(x.a.cmp(&y.a)));

    // shared names
    let env = Regex::new(r"\b[A-Z][A-Z0-9]{2,}(?:_[A-Z0-9]+)+\b").expect("fixed");
    let reference = Regex::new(
        r#"(?m)["']?(secretName|serviceAccountName|serviceAccount|configMapName|runtimeClassName|priorityClassName|claimName|storageClassName|app|name)["']?\s*:\s*["']?([A-Za-z][A-Za-z0-9._-]{4,})"#,
    )
    .expect("fixed");
    let mut uses: HashMap<String, BTreeMap<usize, At>> = HashMap::new();
    for (i, files) in owned.iter().enumerate() {
        for f in files {
            if !matches!(
                ext(f),
                "yaml" | "yml" | "json" | "toml" | "py" | "rs" | "sh" | "tf"
            ) {
                continue;
            }
            let Ok(text) = snapshot.read(f) else { continue };
            let manifest_like = text.contains("apiVersion");
            for (n, l) in text.lines().enumerate() {
                for c in env.find_iter(l) {
                    uses.entry(c.as_str().into())
                        .or_default()
                        .entry(i)
                        .or_insert_with(|| short(f, n + 1));
                }
                if matches!(ext(f), "yaml" | "yml" | "json") {
                    for c in reference.captures_iter(l) {
                        if &c[1] == "name" && !manifest_like {
                            continue;
                        }
                        uses.entry(c[2].into())
                            .or_default()
                            .entry(i)
                            .or_insert_with(|| short(f, n + 1));
                    }
                }
            }
        }
    }
    let mut shared: BTreeMap<(usize, usize), Vec<SharedName>> = BTreeMap::new();
    let mut shared_sorted: Vec<_> = uses.into_iter().collect();
    shared_sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, by_part) in shared_sorted {
        if by_part.len() < 2 || by_part.len() > 4 {
            continue;
        }
        let v: Vec<_> = by_part.iter().collect();
        for (x, (a, at_a)) in v.iter().enumerate() {
            for (b, at_b) in &v[x + 1..] {
                shared.entry((**a, **b)).or_default().push(SharedName {
                    name: name.clone(),
                    a: (*at_a).clone(),
                    b: (*at_b).clone(),
                });
            }
        }
    }
    let mut shared_names: Vec<Shared> = shared
        .into_iter()
        .map(|((a, b), mut v)| {
            let count = v.len();
            v.truncate(5);
            Shared {
                a: names[a].clone(),
                b: names[b].clone(),
                count,
                names: v,
            }
        })
        .collect();
    shared_names.sort_by(|x, y| y.count.cmp(&x.count).then(x.a.cmp(&y.a)));

    // repo-map style ranking
    let mut defs: Vec<(usize, String, String, String, usize)> = Vec::new();
    let mut definers: HashMap<String, usize> = HashMap::new();
    for (i, files) in owned.iter().enumerate() {
        for f in files.iter().filter(|f| is_code(f)) {
            for (kind, name, line) in outline_defs(g, f) {
                if name.len() < 5
                    || name.starts_with('_')
                    || COMMON.contains(&name.as_str())
                    || !distinctive(&name)
                {
                    continue;
                }
                *definers.entry(name.clone()).or_default() += 1;
                defs.push((i, kind, name, f.clone(), line));
            }
        }
    }
    let wanted: HashSet<&str> = defs.iter().map(|d| d.2.as_str()).collect();
    let word = Regex::new(r"[A-Za-z_][A-Za-z0-9_]{4,}").expect("fixed");
    let mut mentions: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut texts = Vec::new();
    for f in manifest
        .files
        .iter()
        .map(|f| &f.path)
        .filter(|p| is_code(p))
    {
        if let Ok(t) = snapshot.read(f) {
            texts.push((f, t));
        }
    }
    for (f, t) in &texts {
        let tokens: HashSet<&str> = word
            .find_iter(t)
            .map(|m| m.as_str())
            .filter(|w| wanted.contains(w))
            .collect();
        for w in tokens {
            mentions.entry(w).or_default().push(f.as_str());
        }
    }
    let mut ranking = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let mut mine: Vec<Def> = defs
            .iter()
            .filter(|d| d.0 == i && definers[&d.2] <= 2)
            .filter_map(|(_, kind, def, path, line)| {
                let refs: Vec<&str> = mentions
                    .get(def.as_str())?
                    .iter()
                    .copied()
                    .filter(|f| f != path)
                    .collect();
                if refs.is_empty() {
                    return None;
                }
                let other = refs
                    .iter()
                    .filter(|f| sole(&owners, f).is_some_and(|o| o != i))
                    .count();
                Some(Def {
                    name: def.clone(),
                    kind: kind.clone(),
                    path: path.clone(),
                    line: *line,
                    files: refs.len(),
                    other_parts: other,
                })
            })
            .collect();
        mine.sort_by(|a, b| {
            b.other_parts
                .cmp(&a.other_parts)
                .then(b.files.cmp(&a.files))
                .then(a.name.cmp(&b.name))
        });
        mine.truncate(5);
        ranking.push(Ranked {
            part: name.clone(),
            defs: mine,
        });
    }

    let mut hot_by_part: Vec<Vec<(String, usize)>> = vec![vec![]; parts.len()];
    for (f, n) in &file_commits {
        if let Some(i) = sole(&owners, f) {
            hot_by_part[i].push(((*f).into(), *n));
        }
    }
    let part_info = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut hot = std::mem::take(&mut hot_by_part[i]);
            hot.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            hot.truncate(3);
            let mut files = owned[i].clone();
            files.sort();
            PartFiles {
                name: name.clone(),
                files,
                commits: commits_of[i],
                hot,
            }
        })
        .collect();
    let shared_files = owners.values().filter(|o| o.len() > 1).count();
    let owned_total: usize = owned.iter().map(Vec::len).sum();
    let all_candidates = manifest
        .files
        .iter()
        .filter(|f| !f.path.starts_with("_plumb/") && !is_doc(&f.path))
        .count();
    let result = Computed {
        method: METHOD.into(),
        commit: manifest.commit.clone(),
        min_cochange,
        unowned_files: all_candidates.saturating_sub(owned_total + shared_files),
        shared_files,
        skipped_commits: skipped,
        notes,
        parts: part_info,
        imports,
        cochange,
        shared_names,
        ranking,
    };
    result.save(out)?;
    Ok(result)
}
