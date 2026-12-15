//! The model, behind a small trait so it can be swapped.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::Result;

pub struct Request<'a> {
    pub system: &'a str,
    pub prompt: &'a str,
    pub schema: &'a Value,
    /// The only folder the model may read.
    pub workdir: &'a Path,
    pub max_usd: f64,
    /// Passed to the CLI as `--effort` when given.
    pub effort: Option<&'a str>,
}

pub struct Response {
    pub output: Value,
    pub cost_usd: Option<f64>,
}

pub trait Model: Sync {
    fn name(&self) -> String;
    fn ask(&self, request: &Request) -> Result<Response>;
}

/// An answer already paid for, checked again without asking a model.
pub struct Saved {
    pub name: String,
    pub output: Value,
    pub cost_usd: Option<f64>,
}

impl Model for Saved {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn ask(&self, _: &Request) -> Result<Response> {
        Ok(Response {
            output: self.output.clone(),
            cost_usd: self.cost_usd,
        })
    }
}

pub const MODEL: &str = "claude-opus-5-5";

/// The Claude Code CLI, on the current login, with read-only tools.
pub struct ClaudeCli {
    pub bin: PathBuf,
}

impl ClaudeCli {
    pub fn installed() -> Result<ClaudeCli> {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        let bin = PathBuf::from(home).join(".local/bin/claude");
        if !bin.exists() {
            return Err(format!("{} is not installed", bin.display()));
        }
        Ok(ClaudeCli { bin })
    }

    pub fn args(request: &Request) -> Vec<String> {
        let budget = request.max_usd.to_string();
        let schema = request.schema.to_string();
        let mut args: Vec<String> = [
            "-p",
            "--restricted",
            "--safe-mode",
            "--strict-mcp-config",
            "--tools",
            "Read,Grep,Glob",
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
            "--no-session-persistence",
            "--model",
            MODEL,
            "--max-budget-usd",
            &budget,
            "--output-format",
            "json",
            "--json-schema",
            &schema,
            "--system-prompt",
            request.system,
        ]
        .map(String::from)
        .to_vec();
        if let Some(effort) = request.effort {
            args.extend(["--effort".into(), effort.into()]);
        }
        args
    }

    /// Whether this CLI lists `--effort`. Reads `--help` only; no model is called.
    pub fn supports_effort(&self) -> bool {
        Command::new(&self.bin)
            .arg("--help")
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("--effort"))
    }
}

impl Model for ClaudeCli {
    fn name(&self) -> String {
        format!("{MODEL} through Claude Code")
    }

    fn ask(&self, request: &Request) -> Result<Response> {
        let mut command = Command::new(&self.bin);
        command
            .args(Self::args(request))
            .current_dir(request.workdir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Use the owner's login, not a key that happens to be in the shell.
        for var in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDECODE"] {
            command.env_remove(var);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("cannot run claude: {e}"))?;
        let mut stdin = child.stdin.take().expect("piped");
        let prompt = request.prompt.to_string();
        let writer = std::thread::spawn(move || stdin.write_all(prompt.as_bytes()));
        let out = child
            .wait_with_output()
            .map_err(|e| format!("claude: {e}"))?;
        let _ = writer.join();
        parse(&out.stdout).map_err(|e| {
            let stderr = String::from_utf8_lossy(&out.stderr);
            format!("claude ({}): {e}\n{}", out.status, stderr.trim())
        })
    }
}

/// Read the `--output-format json` result.
pub fn parse(stdout: &[u8]) -> Result<Response> {
    let v: Value = serde_json::from_slice(stdout).map_err(|_| {
        let text: String = String::from_utf8_lossy(stdout).chars().take(500).collect();
        format!("output was not JSON: {text:?}")
    })?;
    let cost_usd = v["total_cost_usd"].as_f64();
    let subtype = v["subtype"].as_str().unwrap_or("");
    let failed = v["is_error"].as_bool().unwrap_or(false) || subtype.starts_with("error");
    let output = match &v["structured_output"] {
        Value::Null => v["result"]
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok()),
        o => Some(o.clone()),
    };
    match output {
        Some(output) if !failed && output.is_object() => Ok(Response { output, cost_usd }),
        _ => Err(format!(
            "no usable answer (result: {subtype:?}, cost: {}): {}",
            cost_usd.map_or("unknown".into(), |c| format!("${c:.2}")),
            v["result"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(500)
                .collect::<String>()
        )),
    }
}
