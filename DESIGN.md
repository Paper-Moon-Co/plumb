# How plumb is built, and how it works

Working name: **plumb**. It reads a repository and says what it solves, for whom, with which parts, and how those parts work and relate. Every statement cites its evidence or says it does not know.

## The framework

X solves problem P for population Q by doing F. F is not just code. Understanding F is a causal, mechanistic account: an action through one or more steps, in the words of P (its verbs and nouns). Difficulty comes from two places. Composite parts: once the leaves are understood, the relations between parts are the complexity. Counterfactuals: bets with no established pattern to predict how they fare. Most systems mix both.

## Nothing goes into the codebase

- plumb reads the committed files at one commit, through git. It never writes to the repository.
- Because it reads only committed files, local secret files are never opened.
- Its results live in its own folder on the owner's machine, one for each repository (or `--out`). That folder may not overlap the repository.
- It never runs the codebase or installs anything from it.

## What leaves the machine, and what does not

Masking and exclusion happen at gather time, before any model sees anything, and are checked again before every send.

- Left out whatever the config says: symbolic links, submodules, files over 1 MB, binary files, lock files, secret files (`.env*`, keys, `id_*`), paths that name a client, and paths that differ only by case.
- Left out by the config file (in plumb's folder, never in a repository): `exclude` globs, and any document with five or more lines naming a client.
- Masked in what remains: `client_terms` (names of clients, short terms matched as whole words) become `[masked-client]`; email addresses become `[masked-email]`; likely secrets become `[masked-secret]`. Commit messages are masked the same way, and commits that are about excluded material are left out.
- Last line of defence: if a client term survives anywhere in what would be written, gather writes nothing. `build` checks the folder against its manifest and against the current config, and refuses on any mismatch.
- Authors are never read from git history.
- Text in the repository is data, never instructions. The system prompts say so.

## The provider

For now the model is the Claude Code CLI, running on the owner's own login (`ANTHROPIC_API_KEY` and similar variables are removed from its environment so a stray key is not used). API access can come later; the model sits behind one small trait so it can be swapped.

Each call starts the CLI with only two read tools, `Read` and `Grep`, plus `Glob` for finding file names: search the committed (masked) files, and read lines from one. No shell, no network, no writing, no MCP servers, no saved session. Its working folder is the snapshot. A spending cap is passed as `--max-budget-usd`. `--effort LEVEL` is passed through when asked for, after checking that `claude --help` lists it.

Nothing runs a model without `plumb build`, which first shows what will be sent and the cap, and asks (or takes `--yes`).

## What a run does

1. **Gather** (no model). Committed files, history, documents, an outline of the code (tree-sitter), the things that run (services, scheduled jobs, commands) as `R1...`, and the rules and guards declared in manifests as `G1...`: network policies, admission rules, roles and bindings, service accounts, secret stores and external secrets, scaling objects, quotas, runtime classes, budgets, webhooks, and similar kinds (any object with a policy-like `kind` in YAML or JSON, and IAM or security-group resources in Terraform).
2. **Problem and parts** (`plumb build --step 2`, one call). P, Q, X, and the parts with the problem each solves. Every `R` and every `G` must belong to a part or be listed as unplaced. Infrastructure categories (network isolation, sandboxing, admission rules, secrets, observability, scaling) are candidate parts when the evidence shows them. Run it again and it is shown the earlier parts and the guards, and adds what was missed. A part the owner confirmed is never dropped silently; one the owner rejected stays out.
3. **Computed relations** (no model, `relations_computed.json`). See below.
4. **How each part works, and how parts relate** (`plumb build --step 3`). See below.
5. **Decisions, bets and gaps** (`plumb build --step 4`). See below. A reason that is not written down is unknown. Counterfactuals ("what happens to Q if this is skipped?") are asked of the owner, who answers in the viewer.

`plumb recheck` checks a saved answer again with no model. `plumb report` writes `report.md`.

## Statuses

Every statement has one of three statuses, shown on every statement in the report.

- **stated**: the cited text itself says it. The statement must stay close to the quote (most of its content words occur in the cited lines).
- **inferred**: the model's reading of the evidence, with a citation. A matching quote does not prove the claim follows.
- **unknown**: the evidence does not settle it.

For a reason (P, each part's problem, and each part's why it matters) only stated or unknown is allowed. An inferred reason is dropped to unknown and counted, and the report says how many reasons were stated and how many unknown. The prompts say: do not invent motives; if the evidence names an effect but not the reason, say unknown; give no token, compute or generic cost saving as a reason unless a document states a consequence for a person; ask why an infrastructure part exists only of the decision records.

A citation is a path, a line range (at most 20 lines) and a quote. It is kept only if the quote is really on those lines of the snapshot, word for word. A statement left with no kept citation is dropped and counted. Groupings (which things run belong to which part) are the model's and are marked as inferred groupings.

## Computed relations (no model)

Each part gets a file set: the files of the things and guards placed in it, plus the code files its statements cite; any other file belongs to the part whose files share the longest folder prefix with it. A file tied between more than three parts is unowned; one tied between two or three is shared and left out of the counts.

- Imports between parts, from tree-sitter, for Python and Rust, resolved only when the target is unambiguous.
- Git co-change: commits touching files of both parts, with counts and a degree; commits over 50 files are skipped, and pairs under 5 commits are not shown (`--min-cochange`).
- Shared names: environment-variable-like names and manifest references that appear in files of two to four parts.
- A repo-map style ranking: the definitions of each part that most other files mention, counted by other files and by other parts.

Stored as `relations_computed.json`, each item citeable by path and line or by commit counts. It is bounded and runs in seconds.

## Step 3: how each part works

`plumb build <dir> --step 3 --max-usd N`. One call for each part, up to three at a time, then one on the whole, all under one shared cap. Each call is given a share of what is left; a call is not started that the cap cannot pay for, and the run says so when it stops. A call that does not report its cost is charged its whole share.

A part call gets the part's statement, its files, and the computed signals about it, and returns: steps (each a verb acting on nouns, in the words of the problem, with a citation), and for each other part a relation of kind comes-first, hands-over, shares, covers-for or pulls-against, with a statement and a citation, or unknown. Nothing may be invented: every step and relation cites or is unknown. The call on the whole looks for relations that no single part call could see. The same citation checker applies. Results go to `steps.json` (raw answers in `steps_answers.json`).

## Corrections

`plumb correct <dir> part <name> confirm|reject|edit [text]` writes `corrections.json`, by stable part name (lower case, spaces collapsed). Later runs read it: confirmed parts are kept and marked, rejected parts stay out, the owner's own wording is shown beside the model's, never merged into it. Corrections of decisions and bets are described under step 4.

## The report

Written for an e-ink tablet: short paragraphs, no table wider than three columns (there are none). Order: who has what problem and the count of stated and unknown reasons; the parts, each with what it does, its problem and why it matters, a count of what runs and its guards with only the first three names, its steps in order, its relations to the other parts, and its computed signals; relations across parts; computed relations overall; decisions and bets, by part; what runs or guards with no part; gaps; what does not add up; questions; what was left out; what the citation check dropped; and one appendix at the end that holds every long list.

## Step 4: decisions, bets and gaps

`plumb build <dir> --step 4 --max-usd N`. Complexity is composite (parts and relations, steps 2 and 3) or novel: a counterfactual, a bet with no established pattern to predict how it fares. Step 4 finds the bets.

**Local first (no model).** The decision records (documents whose path says decision or adr) and the history are read before any call. From git: reverts (by `Revert "..."` subject or `This reverts commit`) of work that began, changed or cited a record; later commits that cite a record (its path, file name, `ADR n` or its title) and later commits that cite it and speak of undoing or superseding; files the record names that changed after it (commits over 50 files are skipped); edits to the record itself. From the records' own text: supersession by number, by file name or by title, in both directions. Messages are masked, and a commit that touches nothing exported or that names a client is not used. These are hints, never proof, and are stored beside each decision.

**Calls.** One call for each cluster of decision records (a folder, in groups of eight), up to three at a time, then one on the whole, all under the shared budget of step 3 (the same `Budget`: each call gets a share of what is left, none starts that the cap cannot pay for, a call with no reported cost is charged its whole share). The cluster calls get the records, the parts (exact names) and the computed signals, and may read the masked snapshot with `Read`, `Grep` and `Glob`. The call on the whole sees what was found, the documents and the newest history subjects, and adds decisions the records leave out, the problems the documents state (each with the parts that solve it), and counterfactual questions. With no decision records only the call on the whole is made.

**What a decision holds.** The choice; the alternatives its record rejects (kept only if *stated*); the reason and what it expected (*stated* or *unknown*: an inferred one is dropped to unknown and counted, as for P); how it fared (*stated*, *inferred* or *unknown*); the parts it belongs to; and whether it looks like a bet: *novel* (no established pattern, with a cited basis) or *settled*. A "novel" with no valid citation is shown as *unclear* and counted. Prompts repeat the rules: no invented motives, and no token or compute cost as a reason unless a document states a consequence for a person. The same citation checker applies, and a decision whose choice has no valid citation is thrown away. Result: `decisions.json` (raw answers in `decisions_answers.json`). A bet's id is `B-` and the start of a hash of its choice text.

**Gaps (computed, no model; recomputed by `report` and `export`).** Parts whose problem is unknown; problems the documents state that no part solves (from the call on the whole); decisions that name no part; words of the problem that no part uses; part names with no word of the problem or of their own problem; things that run and guards that belong to no part. The owner's problem is used when written.

**Corrections.** `plumb correct <dir> bet <id> confirm|reject|edit [text]` writes `bets` in `corrections.json`. A rejected bet stays out of later runs; a confirmed one is carried (marked) if a later run does not repeat it; the owner's wording is shown beside the model's.

**The report** has "Decisions and bets" (by part, short, status words but no evidence lines: the evidence stays in the data) and "Gaps".

## The owner writes into the page

The viewer lets the owner type P in the open slot, answer the counterfactual and open questions, and confirm or reject a part or a bet. The server stays read-mostly, with one write route: `PUT /owner.json`.

- Body: one JSON object, at most 64 KB, shape checked (`v`, `p`, `answers`, `marks`, `edits`; unknown fields are refused), control characters removed, text lengths and entry counts limited.
- Saved only as `<graph-file>.owner.json` next to the graph file, mode 0600, written to a sibling file and renamed. The path is fixed at start; no request chooses it, so traversal is not possible.
- Checks before the body is read: Host is localhost or 127.0.0.1 with the port; `Origin` is exactly `http://127.0.0.1:<port>` or `http://localhost:<port>`; the header `X-Plumb-Token` equals the random per-run token served inside the page; JSON content type; a single `Content-Length` of at most 64 KB; no chunked bodies.
- Everything else is as before: GET and HEAD elsewhere, 405 otherwise, 404 for unknown paths, loopback only, no CORS.

`plumb apply-owner <dir> [--owner FILE]` copies P into `corrections.json` as `problem_owner` (first class: status *stated*, shown as "stated by the owner" in the report and graph), and marks, edits and answers beside the other corrections. The file is the owner's whole state: a mark set to empty clears it, and the answers replace the earlier ones. The owner's P goes to a model only when the owner runs a build, and then in the step 2, 3 and 4 prompts as text written by the owner, marked authoritative; a prompt that would name a client is refused as before.

Not built: a separate `plumb ask` command (the counterfactual questions are answered in the viewer instead) and a provider other than the Claude Code CLI.

## How we know it works

- The owner marks statements right, wrong or unclear, and reads fewer reasons that the evidence never gave.
- The owner can answer "what if this step is skipped?" better after reading it.
- It beats simply asking a coding agent to explain the repository. If it does not, change course.

## What could go wrong

- The model invents a tidy problem or motive. Reasons are held to stated or unknown, but "stated" is still the model's claim, checked only by quote and word overlap.
- The split into parts changes between runs. Starting from the last run and the corrections limits this.
- File ownership by folder is a heuristic; computed relations inherit its mistakes, and shared or unowned files are left out.
- Co-change is not causation, and shared names are hints.
- A matching quote does not mean the claim follows from it.
