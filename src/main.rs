use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use plumb::model::{ClaudeCli, Model, Saved};
use plumb::{
    config, corrections, decisions, export, gather, owner, propose, relate, report, serve, steps,
    Result,
};

const USAGE: &str = "plumb: what does this repository solve, for whom, and with which parts?

  plumb gather <repo> [--out DIR] [--rev REV] [--config FILE]
  plumb build  <dir>  --max-usd N [--step 2|3|4] [--effort LEVEL] [--yes] [--config FILE]
               step 2 (default): problem and parts; run again to add missed parts
               step 3: how each part works and how parts relate, under one shared cap
               step 4: decisions and bets, and the gaps, under one shared cap
  plumb relate <dir> [--min-cochange N]   computed relations between parts, no model
  plumb correct <dir> part <name> confirm|reject|edit [text]
  plumb correct <dir> bet <id> confirm|reject|edit [text]
  plumb apply-owner <dir> [--owner FILE]  copy what the owner typed in the viewer
               (the problem, marks, answers) into the result folder, no model
  plumb recheck <dir> [--config FILE]     check the saved answer again, no model
  plumb report <dir>
  plumb export <dir> [--out FILE] [--config FILE]
               one self-contained graph file from a result folder, no model
  plumb serve  <graph-file> [--port N]    show it as a local website, no model

gather uses no model and writes only to plumb's own folder
(~/.local/share/plumb/, or --out). The config file (default config.toml there)
holds `exclude` globs and `client_terms`.";

#[derive(Default)]
struct Args {
    target: Option<PathBuf>,
    out: Option<PathBuf>,
    config: Option<PathBuf>,
    rev: Option<String>,
    max_usd: Option<f64>,
    yes: bool,
    step: Option<String>,
    effort: Option<String>,
    min_cochange: Option<usize>,
    port: Option<u16>,
    owner: Option<PathBuf>,
    rest: Vec<String>,
}

fn parse(args: impl Iterator<Item = String>, allowed: &[&str]) -> Result<Args> {
    let mut a = Args::default();
    let mut args = args;
    while let Some(arg) = args.next() {
        if arg.starts_with('-') {
            if !allowed.contains(&arg.as_str()) {
                return Err(format!("unknown option {arg}\n\n{USAGE}"));
            }
            if arg == "--yes" {
                a.yes = true;
                continue;
            }
            let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
            match arg.as_str() {
                "--out" => a.out = Some(value.into()),
                "--owner" => a.owner = Some(value.into()),
                "--config" => a.config = Some(value.into()),
                "--rev" => a.rev = Some(value),
                "--step" => a.step = Some(value),
                "--effort" => a.effort = Some(value),
                "--port" => {
                    a.port = Some(
                        value
                            .parse()
                            .map_err(|_| format!("{arg}: not a port: {value}"))?,
                    )
                }
                "--min-cochange" => {
                    a.min_cochange = Some(
                        value
                            .parse()
                            .map_err(|_| format!("{arg}: not a number: {value}"))?,
                    )
                }
                _ => {
                    let n: f64 = value
                        .parse()
                        .map_err(|_| format!("{arg}: not a number: {value}"))?;
                    if !(n.is_finite() && n > 0.0) {
                        return Err(format!("{arg} must be more than zero"));
                    }
                    a.max_usd = Some(n);
                }
            }
        } else if a.target.is_none() {
            a.target = Some(arg.into());
        } else {
            a.rest.push(arg);
        }
    }
    Ok(a)
}

fn no_rest(a: &Args) -> Result<()> {
    if a.rest.is_empty() {
        Ok(())
    } else {
        Err(USAGE.into())
    }
}

fn confirm(yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    print!("Send it? [y/N] ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        Err("not sent".into())
    }
}

/// Compute the relations between the parts of `built`, and say how many.
fn relate_now(dir: &std::path::Path, built: &propose::Built, min: usize) -> Result<()> {
    let manifest: gather::Manifest = gather::read_json(&dir.join("manifest.json"))?;
    let gathered: gather::Gathered = gather::read_json(&dir.join("gather.json"))?;
    let c = relate::compute(dir, &manifest, &gathered, built, min)?;
    println!(
        "relations (computed): {} import pairs, {} co-change pairs (at least {min} commits), {} shared-name pairs; {} files unowned, {} shared",
        c.imports.len(),
        c.cochange.len(),
        c.shared_names.len(),
        c.unowned_files,
        c.shared_files
    );
    Ok(())
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    match command.as_str() {
        "gather" => {
            let a = parse(args, &["--out", "--rev", "--config"])?;
            no_rest(&a)?;
            let (config, config_path) = config::load(a.config.as_deref())?;
            if config.client_terms.is_empty() {
                eprintln!("warning: no client terms configured; nothing is masked as a client");
            }
            let (out, m, g) = gather::gather(&gather::Options {
                repo: a.target.ok_or(USAGE)?,
                out: a.out,
                rev: a.rev.unwrap_or_else(|| "HEAD".into()),
                config,
                config_path,
            })?;
            let tokens: usize = m.files.iter().map(|f| f.chars).sum::<usize>() / 4;
            println!("gathered {} at {}", g.name, &g.commit[..12]);
            println!(
                "  exported   {} files, about {tokens} tokens",
                m.files.len()
            );
            println!(
                "  left out   {} files (see manifest.json)",
                m.excluded.len()
            );
            println!(
                "  masked     {} client mentions, {} emails, {} likely secrets",
                m.masked.client, m.masked.email, m.masked.secret
            );
            println!(
                "  history    {} commits, {} messages left out",
                g.history.commits, g.history.omitted
            );
            println!("  runs       {} things", g.runnables.len());
            println!("  guards     {} rules and guards", g.guards.len());
            println!("  documents  {}", g.documents.len());
            println!("  folder     {}", out.display());
        }
        "build" => {
            let a = parse(
                args,
                &["--max-usd", "--yes", "--config", "--step", "--effort"],
            )?;
            no_rest(&a)?;
            let dir = a.target.clone().ok_or(USAGE)?;
            let max = a.max_usd.ok_or("build needs a spending cap: --max-usd N")?;
            let step = a.step.clone().unwrap_or_else(|| "2".into());
            if !["2", "3", "4"].contains(&step.as_str()) {
                return Err(format!("--step must be 2, 3 or 4, not {step}"));
            }
            let (config, _) = config::load(a.config.as_deref())?;
            let mut plan = propose::plan(&dir, &config)?;
            plan.effort = a.effort.clone();
            let model = ClaudeCli::installed()?;
            if a.effort.is_some() && !model.supports_effort() {
                return Err("this claude does not list --effort in --help".into());
            }
            let built_before: Option<propose::Built> =
                gather::read_json(&dir.join("build.json")).ok();
            if step == "3" || step == "4" {
                let built = built_before
                    .filter(|b| b.snapshot == propose::snapshot_id(plan.manifest_ref()))
                    .ok_or("no current step 2 result; run `plumb build --step 2` first")?;
                let computed = match relate::Computed::load(&dir) {
                    Ok(c) if c.commit == built.commit => c,
                    _ => relate::compute(
                        &dir,
                        plan.manifest_ref(),
                        plan.gathered_ref(),
                        &built,
                        relate::MIN_COCHANGE,
                    )?,
                };
                if step == "4" {
                    let (records, calls) = decisions::preview(&plan);
                    println!("To be sent to {}:", model.name());
                    println!(
                        "  {calls} calls: one for each cluster of the {records} decision records (up to {} at a time), and one on the whole",
                        steps::PARALLEL
                    );
                    println!("  on request   any of {} masked files", plan.files);
                    if plan.corrections.problem_owner.is_some() {
                        println!("  includes     the problem as you wrote it, marked as yours");
                    }
                    println!("  spending cap ${max}, shared by every call");
                    confirm(a.yes)?;
                    let done = decisions::run(
                        &plan,
                        &built,
                        &computed,
                        &model,
                        &steps::Options {
                            max_usd: max,
                            parallel: steps::PARALLEL,
                            effort: a.effort.as_deref(),
                        },
                    )?;
                    let bets = done.decisions.iter().filter(|d| d.bet == "novel").count();
                    println!(
                        "decisions: {} found, {bets} look like bets; {} questions for you; {} calls, ${:.2} of ${max}, {} statements dropped, {} citations failed, {} inferred reasons dropped",
                        done.decisions.len(),
                        done.counterfactuals.len(),
                        done.calls,
                        done.spent_usd,
                        done.dropped.len(),
                        done.bad_citations.len(),
                        done.inferred_reasons_dropped
                    );
                    if let Some(why) = done.stopped {
                        println!("{why}");
                    }
                    return Ok(());
                }
                let parts = built
                    .parts
                    .iter()
                    .filter(|p| !plan.corrections.rejected(&p.name))
                    .count();
                println!("To be sent to {}:", model.name());
                println!(
                    "  {} calls, one for each of {parts} parts, up to {} at a time",
                    parts,
                    steps::PARALLEL
                );
                println!("  and one on the whole, if the cap allows");
                println!("  on request   any of {} masked files", plan.files);
                println!("  spending cap ${max}, shared by every call");
                confirm(a.yes)?;
                let done = steps::run(
                    &plan,
                    &built,
                    &computed,
                    &model,
                    &steps::Options {
                        max_usd: max,
                        parallel: steps::PARALLEL,
                        effort: a.effort.as_deref(),
                    },
                )?;
                let ok = done.parts.iter().filter(|p| p.state == "done").count();
                println!(
                    "steps: {ok} of {} parts explained, {} calls, ${:.2} of ${max}, {} statements dropped, {} citations failed",
                    done.parts.len(),
                    done.calls,
                    done.spent_usd,
                    done.dropped.len(),
                    done.bad_citations.len()
                );
                if let Some(why) = done.stopped {
                    println!("{why}");
                }
                return Ok(());
            }
            println!("To be sent to {}:", model.name());
            println!(
                "  now          a prompt of about {} tokens",
                plan.prompt_tokens
            );
            println!(
                "  on request   any of {} masked files, about {} tokens in all",
                plan.files, plan.snapshot_tokens
            );
            println!("  spending cap ${max}");
            confirm(a.yes)?;
            let built = plan.run(&model, max)?;
            let cost = built
                .cost_usd
                .map_or("unknown".into(), |c| format!("${c:.2}"));
            println!(
                "built: {} parts, {} statements dropped, {} citations failed, {} inferred reasons dropped, cost {cost}",
                built.parts.len(),
                built.dropped.len(),
                built.bad_citations.len(),
                built.inferred_reasons_dropped
            );
            relate_now(&dir, &built, relate::MIN_COCHANGE)?;
        }
        "relate" => {
            let a = parse(args, &["--min-cochange"])?;
            no_rest(&a)?;
            let dir = a.target.ok_or(USAGE)?;
            let built: propose::Built = gather::read_json(&dir.join("build.json"))?;
            relate_now(&dir, &built, a.min_cochange.unwrap_or(relate::MIN_COCHANGE))?;
        }
        "correct" => {
            let a = parse(args, &[])?;
            let dir = a.target.ok_or(USAGE)?;
            let mut rest = a.rest.into_iter();
            let what = rest.next().ok_or(USAGE)?;
            if what != "part" && what != "bet" {
                return Err(USAGE.into());
            }
            let name = rest.next().ok_or(USAGE)?;
            let action = match rest.next().ok_or(USAGE)?.as_str() {
                "confirm" => corrections::Action::Confirm,
                "reject" => corrections::Action::Reject,
                "edit" => corrections::Action::Edit(rest.collect::<Vec<_>>().join(" ")),
                _ => return Err(USAGE.into()),
            };
            if what == "bet" {
                let known: Vec<String> = decisions::load(&dir)
                    .map(|d| d.decisions.iter().map(|d| d.id.clone()).collect())
                    .ok_or("no decisions yet; run `plumb build --step 4` first")?;
                corrections::correct_bet(&dir, &name, action, &known)?;
            } else {
                let built: propose::Built = gather::read_json(&dir.join("build.json"))?;
                let known: Vec<String> = built.parts.iter().map(|p| p.name.clone()).collect();
                corrections::correct(&dir, &name, action, &known)?;
            }
            println!("recorded in {}", dir.join("corrections.json").display());
        }
        "apply-owner" => {
            let a = parse(args, &["--owner"])?;
            no_rest(&a)?;
            let dir = a.target.ok_or(USAGE)?;
            let file = a
                .owner
                .unwrap_or_else(|| owner::path_for(&dir.join(export::FILE)));
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            if bytes.len() > owner::MAX_BODY {
                return Err(format!("{} is too large", file.display()));
            }
            let saved =
                owner::Owner::parse(&bytes).map_err(|e| format!("{}: {e}", file.display()))?;
            let done = owner::apply(&dir, &saved)?;
            println!(
                "applied from {}: problem {}, {} part marks or edits, {} bet marks or edits, {} answers",
                file.display(),
                done.problem,
                done.parts,
                done.bets,
                done.answers
            );
            for id in &done.skipped {
                println!("  skipped {id}: no such part or bet in this result");
            }
            println!("recorded in {}", dir.join("corrections.json").display());
            println!(
                "  next       plumb report {0}; plumb export {0}",
                dir.display()
            );
        }
        "recheck" => {
            let a = parse(args, &["--config"])?;
            no_rest(&a)?;
            let dir = a.target.ok_or(USAGE)?;
            let (config, _) = config::load(a.config.as_deref())?;
            let read = |name: &str| -> Result<serde_json::Value> {
                let text =
                    std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
                serde_json::from_str(&text).map_err(|e| format!("{name}: {e}"))
            };
            let before = read("build.json")?;
            let model = Saved {
                name: before["model"].as_str().unwrap_or("unknown").into(),
                output: read("answer.json")?,
                cost_usd: before["cost_usd"].as_f64(),
            };
            let built = propose::plan(&dir, &config)?.run(&model, 0.0)?;
            let placed: usize = built.parts.iter().map(|p| p.runs.len()).sum();
            let guarded: usize = built.parts.iter().map(|p| p.guards.len()).sum();
            println!(
                "rechecked: {} parts, {placed} running things and {guarded} guards placed, {} inferred reasons dropped",
                built.parts.len(),
                built.inferred_reasons_dropped
            );
            relate_now(&dir, &built, relate::MIN_COCHANGE)?;
        }
        "report" => {
            let a = parse(args, &[])?;
            no_rest(&a)?;
            println!("{}", report::write(&a.target.ok_or(USAGE)?)?.display());
        }
        "export" => {
            let a = parse(args, &["--out", "--config"])?;
            no_rest(&a)?;
            let dir = a.target.ok_or(USAGE)?;
            let (config, _) = config::load(a.config.as_deref())?;
            let s = export::export(&dir, a.out.as_deref(), &config)?;
            println!(
                "exported {} parts, {} steps, {} relations, {} citations{}",
                s.parts,
                s.steps,
                s.relations,
                s.citations,
                if s.steps_done {
                    ""
                } else {
                    " (steps: not yet worked out)"
                }
            );
            if s.decisions_done {
                println!("  decisions  {}", s.decisions);
            } else {
                println!("  decisions  not yet found (step 4)");
            }
            println!("  graph file {}", s.path.display());
            println!("  next       plumb serve {}", s.path.display());
        }
        "serve" => {
            let a = parse(args, &["--port"])?;
            no_rest(&a)?;
            let file = a.target.ok_or(USAGE)?;
            let server = match a.port {
                Some(p) => serve::bind(&file, p)?,
                None => serve::bind_default(&file)?,
            };
            serve::install_interrupt_handler();
            println!("serving {} at {}", file.display(), server.url());
            println!("only this machine can reach it; Ctrl-C stops it");
            println!(
                "what you type in the page is saved to {}",
                server.owner_file().display()
            );
            server.run(&serve::INTERRUPTED)?;
            println!("stopped");
        }
        "help" | "--help" | "-h" => println!("{USAGE}"),
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
