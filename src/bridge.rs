//! `grade`, `receipt` and `packet`: find the Python tools and run them.

use std::env;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::cli::{self, Failure};

/// The script behind a bridged command.
pub fn script(command: &str) -> Option<&'static str> {
    match command {
        "grade" => Some("grader.py"),
        "receipt" => Some("receipt_pack.py"),
        "packet" => Some("packet.py"),
        _ => None,
    }
}

/// The directory holding `script`. An explicit location that lacks it is an error.
pub fn locate(explicit: Option<OsString>, script: &str) -> Result<PathBuf, Failure> {
    let has = |dir: &Path| dir.join(script).is_file();
    let require = |dir: PathBuf, origin: &str| {
        if has(&dir) {
            Ok(dir)
        } else {
            Err(Failure::missing(format!("{origin} does not hold {script}")))
        }
    };
    if let Some(dir) = explicit {
        return require(PathBuf::from(dir), "--tools-dir");
    }
    if let Some(home) = env::var_os("CONJECTION_HOME").filter(|v| !v.is_empty()) {
        return require(
            PathBuf::from(home).join("lean-aci"),
            "CONJECTION_HOME/lean-aci",
        );
    }
    if let Some(dir) = cli::load_config()?.tools_dir {
        return require(dir, "config tools_dir");
    }
    let exe = env::current_exe().and_then(|p| p.canonicalize()).ok();
    exe.as_deref()
        .and_then(Path::parent)
        .into_iter()
        .flat_map(|dir| {
            [
                "../lean-aci",
                "../../lean-aci",
                "../share/conjection/lean-aci",
            ]
            .map(|relative| dir.join(relative))
        })
        .find(|dir| has(dir))
        .ok_or_else(|| {
            Failure::missing(format!(
                "cannot find {script}; pass --tools-dir or set CONJECTION_HOME"
            ))
        })
}

/// Refuses `grade` and `receipt` tools from before v0.4.1, which could still accept a proof.
pub fn require_withdrawn(dir: &Path, script: &str) -> Result<(), Failure> {
    if script == "packet.py" {
        return Ok(());
    }
    let source = std::fs::read(dir.join(script))
        .map_err(|err| Failure::io(format!("cannot read {script}: {err}")))?;
    if String::from_utf8_lossy(&source).contains("ACCEPTANCE_WITHDRAWN") {
        return Ok(());
    }
    Err(Failure::missing(format!(
        "{script} is older than v0.4.1; update the checkout that holds the Python tools"
    )))
}

fn command(dir: PathBuf, script: &str, args: &[OsString]) -> Command {
    // Absolute, so a directory starting with `-` is never read as a Python option.
    let dir = dir.canonicalize().unwrap_or(dir);
    let mut python = Command::new("python3");
    python
        .arg(dir.join(script))
        .args(args)
        .env("PYTHONPYCACHEPREFIX", cli::cache_dir().join("pycache"));
    python
}

fn spawn_failure(err: io::Error) -> Failure {
    match err.kind() {
        io::ErrorKind::NotFound => Failure::missing("python3 was not found"),
        _ => Failure::io(format!("cannot run python3: {err}")),
    }
}

/// The child's exit code as ours: 0, 1 and 2 keep their meaning, anything else failed.
pub fn exit_code(child: Option<i32>) -> u8 {
    match child {
        Some(0) => 0,
        Some(2) => 2,
        _ => 1,
    }
}

/// Runs with inherited input and output.
pub fn inherit(dir: PathBuf, script: &str, args: &[OsString]) -> Result<u8, Failure> {
    let status = command(dir, script, args).status().map_err(spawn_failure)?;
    Ok(exit_code(status.code()))
}

/// Runs and captures the child's output.
pub fn capture(dir: PathBuf, script: &str, args: &[OsString]) -> Result<Output, Failure> {
    command(dir, script, args).output().map_err(spawn_failure)
}
