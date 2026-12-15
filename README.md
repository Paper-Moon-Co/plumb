# plumb

**plumb reads a repository and tells you what it is for, who it is for, and how its parts work and fit together, with every claim tied to a quote you can check.**

It is built on one framework. A system X solves a problem P for a group of people Q by doing F. F is not just code: it is whatever solves P, including people and outside services. Understanding F means a causal account, step by step, in the words of the problem rather than the words of the code. plumb asks a model for that account and then holds it to the evidence.

> Status: early and in daily use by its author. Steps 1 to 3 work. Step 4 (decisions and bets) is not built. Expect rough edges.

## What you get

- **The business domain first:** the problem, who has it, and the answer the system gives.
- **The parts**, each with what it does, the problem it solves, and why it exists.
- **How each part works**, as ordered steps, and **how parts relate** (comes first, hands over, shares, covers for, pulls against).
- **Computed signals with no model:** which parts import each other, which change together in git, which share names.
- **What does not add up:** places where the documents disagree with each other or with the code.
- **Honest gaps.** Every statement is marked:
  - *stated*: a cited text says it.
  - *inferred*: the model's reading, with a quote that matched.
  - *unknown*: nothing found settles it. Reasons (why a problem matters, why a part exists) are only kept if stated; an invented reason is dropped to unknown.

A citation is a path, a line range and a quote. It is kept only if the quote is word for word on those lines. A statement left with no valid citation is thrown away and counted.

## Safe by design

- It reads **committed files at one commit**, through git. It never writes to, runs or installs anything from the repository, and it adds no files or conventions to it.
- Results go to its own folder (`~/.local/share/plumb/<repo>-<id>/`), never into the repository.
- Before any model sees anything, it **leaves out** secret files, binaries, lock files, large files and any path or document you list, and **masks** client names, email addresses and likely secrets.
- The model gets only read-only tools (`Read`, `Grep`, `Glob`) confined to a masked copy. No shell, no network, no writing.
- Nothing is sent without `plumb build`, which shows what will be sent and your spending cap first.
- Text in the repository is treated as data, never as instructions.

Read [DESIGN.md](DESIGN.md) for the details, and for what can still go wrong.

## Install

You need a Rust toolchain and git.

```
git clone https://github.com/Paper-Moon-Co/plumb
cd plumb
cargo build --release
```

The binary is `target/release/plumb`.

For now the model is the [Claude Code](https://claude.com/claude-code) CLI at `~/.local/bin/claude`, run on your own login. plumb removes API-key variables from its environment, so a stray key is not used. The model sits behind one small trait so other providers can be added.

## Use

```
# 1. Gather: no model. Writes a filtered, masked snapshot to plumb's folder.
plumb gather /path/to/repo

# 2. Problem and parts: one model call. Shows what is sent and asks first.
plumb build ~/.local/share/plumb/<folder> --max-usd 4

# 3. How each part works and how parts relate: one call per part, one shared cap.
plumb build ~/.local/share/plumb/<folder> --step 3 --max-usd 15

# Read it.
plumb report ~/.local/share/plumb/<folder>      # writes report.md
```

`gather` prints the folder to use. Other commands:

- `plumb relate <dir>`: recompute the computed relations (no model).
- `plumb recheck <dir>`: check a saved answer again against the snapshot (no model).
- `plumb correct <dir> part <name> confirm|reject|edit [text]`: record your judgement of a part. Later runs keep it.

Cost depends on the repository. A mid-sized repository (about 1,000 files) cost a few dollars for step 2 and several more for step 3. The cap is enforced across all calls, and a run stops cleanly when it would be exceeded.

## Configuration

Put `config.toml` in plumb's folder (`~/.local/share/plumb/`), or pass `--config`. It never lives in the repository being read.

```toml
# Paths to leave out entirely. "*" also matches "/". Case does not matter.
exclude = ["secrets/**", "**/.env*", "docs/customers/*"]

# Names that must not reach the model. Short terms (four letters or fewer)
# match only as whole words.
client_terms = ["Acme Corp", "acme", "project-x"]
```

Use `client_terms` for anything you would not want an outside service to read: customer names, internal hostnames, project codenames. plumb refuses to write or send if a listed term survives in what would leave the machine. Masking is best effort, so read the manifest (`manifest.json` in the result folder) before you build, and keep your own judgement about what may be shared.

## Try the graph mock

`mock/` holds a clickable mock of a graph view for a plumb report, with invented data (a made-up bakery). It starts at the business domain and zooms into a part, then into one step or relation, with evidence on demand.

```
cd mock
python3 -m http.server --bind 127.0.0.1 8765
# open http://127.0.0.1:8765/index.html
```

It is a design mock, not yet a viewer for real results.

## Limits

- "Stated" is the model's claim, checked by quote and word overlap. A paraphrase that reuses the quote's words can pass.
- Splitting a system into parts can change between runs. Corrections and re-runs limit this.
- File ownership by folder is a heuristic, so computed relations inherit its mistakes. Imports are read for Python and Rust only.
- Co-change and shared names are hints, not causes.
- It can only read what was committed. A system whose real logic lives in people's heads will come back with a lot of *unknown*, which is the honest answer.

## Licence

plumb is under the PolyForm Noncommercial License 1.0.0 (see [LICENSE](LICENSE)). Personal use, research, education and other noncommercial use are free. Commercial use needs separate permission from the copyright holder. This makes plumb source-available rather than open source.
