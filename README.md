# plumb

**plumb reads a repository and tells you what it is for, who it is for, and how its parts work and fit together, with every claim tied to a quote you can check.**

It is built on one framework. A system X solves a problem P for a group of people Q by doing F. F is not just code: it is whatever solves P, including people and outside services. Understanding F means a causal account, step by step, in the words of the problem rather than the words of the code. plumb asks a model for that account and then holds it to the evidence.

> Status: early and in daily use by its author. Steps 1 to 4 work. Expect rough edges.

## What you get

- **The business domain first:** the problem, who has it, and the answer the system gives.
- **The parts**, each with what it does, the problem it solves, and why it exists.
- **How each part works**, as ordered steps, and **how parts relate** (comes first, hands over, shares, covers for, pulls against).
- **Computed signals with no model:** which parts import each other, which change together in git, which share names.
- **Decisions and bets:** each choice found in the decision records and history, with the alternatives the record rejects, the reason and expectation if a document states them, and whether anything shows how it fared. Computed history signals (reverts, later commits that cite or undo a record, files changed after it, superseding records) sit beside them. A bet is a decision with no established pattern to predict how it fares.
- **What does not add up:** places where the documents disagree with each other or with the code, and computed gaps (parts with no known problem, problems with no part, part names with no word of the problem, things that run with no part).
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

# 4. Decisions, bets and gaps: one call per cluster of decision records (up to
#    three at a time), then one on the whole, one shared cap.
plumb build ~/.local/share/plumb/<folder> --step 4 --max-usd 4

# Read it.
plumb report ~/.local/share/plumb/<folder>      # writes report.md
```

`gather` prints the folder to use. Other commands:

- `plumb relate <dir>`: recompute the computed relations (no model).
- `plumb recheck <dir>`: check a saved answer again against the snapshot (no model).
- `plumb correct <dir> part <name> confirm|reject|edit [text]`: record your judgement of a part. Later runs keep it.
- `plumb correct <dir> bet <id> confirm|reject|edit [text]`: the same for a decision or bet (ids look like `B-3f2a9c1d`, shown in the report). A rejected bet stays out of later runs; a confirmed one is kept even if a later run does not repeat it.
- `plumb apply-owner <dir> [--owner FILE]`: copy what you typed in the viewer (the problem, marks, answers) into the result folder's `corrections.json`. No model.

Cost depends on the repository. A mid-sized repository (about 1,000 files) cost a few dollars for step 2 and several more for step 3. Step 4 makes one call for each cluster of decision records (a folder, in groups of eight) and one more on the whole, so a repository with a handful of records in one or two folders is two to four calls, and at the earlier cost of about $0.3 to $0.5 a call that is roughly $1 to $2. The cap is enforced across all calls, and a run stops cleanly when it would be exceeded.

Step 4 reads the decision records (documents under a folder or file name with `decision` or `adr`) and the history. With no records it makes only the call on the whole, from the history and other documents. History signals are computed first, locally; messages are masked, and a commit that touches nothing exported or names a client is not used.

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

## See it as a graph

Two steps, neither uses a model, so the result can be kept and looked at again for free.

```
# 1. Turn a result folder into one self-contained graph file.
plumb export ~/.local/share/plumb/<folder> [--out FILE]     # default: <folder>/graph.json

# 2. Show it as a zoomable website on this machine.
plumb serve <folder>/graph.json [--port N]                   # prints the URL; Ctrl-C stops it
```

The page starts at the business domain, zooms into a part, then into one step, relation or decision, with the evidence (path, lines, quote) only when you ask. A second view shows how parts relate, a "Decisions and bets" tab lists the decisions by part (the same list is on each part's page) with the counterfactual questions for you and the computed gaps, and a last tab lists what does not add up and the other questions. Your corrections are marked, unknown stays an open slot, and a quiet line at the bottom says which commit, model, spend and date the result came from. Status is carried by line style and hatching, not colour alone.

`export` reads `build.json`, `manifest.json` and, if present, `steps.json`, `decisions.json`, `relations_computed.json`, `gather.json` and `corrections.json`. If step 3 was not run, the graph says "steps: not yet worked out"; if step 4 was not, "decisions: not yet found". The graph file is schema 2; the viewer still reads schema 1 files. It leaves out the snapshot, file contents beyond the cited quotes, authors and absolute paths, and it checks the text again against the client terms (from the folder's manifest and your config): if one survives, it refuses to write.

`serve` serves the viewer page built into the program, the one graph file at `/graph.json`, and the owner's file at `/owner.json`. It listens on 127.0.0.1 only (there is no option to change that), rejects any other path or a Host header that is not localhost or 127.0.0.1, sends no CORS headers and no caching, and sets a strict Content-Security-Policy. It never reads a file named by a URL. It reads the graph file at start and again if the file changes. It has no login: anyone who can use your machine can read the graph.

### Writing into the page

The page lets you write the system's problem P in its open slot, answer the counterfactual and open questions, and confirm or reject a part or a bet. This is the only thing the server writes, and it does it with exactly one extra route, `PUT /owner.json`:

- It accepts one small JSON object (at most 64 KB): your P text, answers and marks, each checked for shape and length, with control characters removed. Anything else is refused.
- It saves the result next to the graph file as `<graph-file>.owner.json` (mode 0600), by writing a sibling file and renaming it, and nowhere else. The place is fixed when the server starts; nothing in a request chooses it.
- It requires the Host to be localhost or 127.0.0.1, an `Origin` of exactly `http://127.0.0.1:<port>` or `http://localhost:<port>`, and a random token that is made for each run and put in the page, so another page open in your browser cannot write. `GET /owner.json` returns what was saved.
- Every other method or path stays GET and HEAD only: 405 for the rest, 404 for unknown paths.

It does not touch the graph file, the result folder or the repository, and nothing you type goes to a model. To use it, run `plumb apply-owner <folder>` (it reads `<folder>/graph.json.owner.json`, or `--owner FILE`): your P becomes `problem_owner` in `corrections.json`, shown in the report and graph as "stated by the owner", and your marks and answers are kept with the other corrections. Only if you run a later build is the P sent to the model, in the step 2, 3 and 4 prompts, marked as authoritative text written by the owner. The owner file holds your own words and may be private; `*.owner.json` is in `.gitignore`.

The graph file holds quotes from the code it describes. Keep it and reuse it, but if it came from private code do not publish it or put it anywhere public. `graph.json` is in `.gitignore` for that reason.

To try it with invented data (a made-up bakery): `plumb serve mock/sample-data.json`.

## Limits

- "Stated" is the model's claim, checked by quote and word overlap. A paraphrase that reuses the quote's words can pass.
- Splitting a system into parts can change between runs. Corrections and re-runs limit this.
- File ownership by folder is a heuristic, so computed relations inherit its mistakes. Imports are read for Python and Rust only.
- Co-change and shared names are hints, not causes.
- Decisions are found in files named as decision records and in the history. A reason or expectation that is not written down is *unknown*, and so is how a decision fared unless something shows it. Bet or settled is the model's call, kept only with a citation. A bet's id comes from the wording of its choice, so a correction can be lost if a later run words the choice differently.
- The gaps compare words, not meaning: a part name that does not share a word with the problem may still be right.
- It can only read what was committed. A system whose real logic lives in people's heads will come back with a lot of *unknown*, which is the honest answer.

## Licence

plumb is under the PolyForm Noncommercial License 1.0.0 (see [LICENSE](LICENSE)). Personal use, research, education and other noncommercial use are free. Commercial use needs separate permission from the copyright holder. This makes plumb source-available rather than open source.
