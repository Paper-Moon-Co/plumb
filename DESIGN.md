# How plumb is built, and how it works

Working name: **plumb**. It reads a repository and says what it solves, for whom, with which parts, and how those parts work and relate. Every statement cites its evidence or says it does not know. Nothing is pushed anywhere; it has no remote.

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
5. **Decisions, bets and gaps** (step 4, not built yet). From decision records and history; a reason that is not written down is unknown. Counterfactuals: "what happens to Q if this step is skipped?" is asked of the owner and compared.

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

`plumb correct <dir> part <name> confirm|reject|edit [text]` writes `corrections.json`, by stable part name (lower case, spaces collapsed). Later runs read it: confirmed parts are kept and marked, rejected parts stay out, the owner's own wording is shown beside the model's, never merged into it. Statement-level corrections come with step 4.

## The report

Written for an e-ink tablet: short paragraphs, no table wider than three columns (there are none). Order: who has what problem and the count of stated and unknown reasons; the parts, each with what it does, its problem and why it matters, a count of what runs and its guards with only the first three names, its steps in order, its relations to the other parts, and its computed signals; relations across parts; computed relations overall; what runs or guards with no part; what does not add up; questions; what was left out; what the citation check dropped; and one appendix at the end that holds every long list.

## Step 4 (planned)

Decisions and bets from the decision records and history, each with what was expected and whether anything shows how it fared; the gaps (problems with no part, parts with no problem, names with no word in the problem); `plumb ask` for the counterfactual question; statement-level corrections; and the choice of API in place of the CLI.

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
