//! What this machine has for running checks. Nothing here runs lean, lake or elan.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

pub struct Check {
    pub name: &'static str,
    /// "ok", "warn" or "missing".
    pub status: &'static str,
    pub required: bool,
    pub detail: String,
    pub hint: Option<&'static str>,
}

fn check(
    name: &'static str,
    required: bool,
    result: Result<String, String>,
    hint: &'static str,
) -> Check {
    let (status, detail, hint) = match result {
        Ok(detail) => ("ok", detail, None),
        Err(detail) => ("missing", detail, Some(hint)),
    };
    Check {
        name,
        status,
        required,
        detail,
        hint,
    }
}

/// The first executable `name` on PATH.
pub fn on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| {
            fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

// Standard output of a probe, if it ran and succeeded.
fn probe(command: &mut Command) -> Option<String> {
    let output = command.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn at_least(version: &str, major: u32, minor: u32) -> bool {
    let mut parts = version
        .split(|c: char| !c.is_ascii_digit())
        .map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(a), Some(b)) => (a, b) >= (major, minor),
        _ => false,
    }
}

fn kernel() -> Result<String, String> {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease")
        .map_err(|_| "not a Linux kernel".to_string())?;
    let detail = format!("Linux {}", release.trim());
    if at_least(release.trim(), 5, 14) {
        Ok(detail)
    } else {
        Err(format!("{detail} is older than 5.14 (cgroup.kill)"))
    }
}

fn cgroup() -> Result<String, String> {
    let controllers = fs::read_to_string("/sys/fs/cgroup/cgroup.controllers")
        .map_err(|_| "no unified cgroup v2 mount".to_string())?;
    let lacking: Vec<&str> = ["memory", "pids", "cpu"]
        .into_iter()
        .filter(|n| !controllers.split_whitespace().any(|c| c == *n))
        .collect();
    if lacking.is_empty() {
        Ok("unified, with memory, pids and cpu".to_string())
    } else {
        Err(format!("missing controllers: {}", lacking.join(", ")))
    }
}

fn bwrap() -> Result<String, String> {
    lean_sandbox_verifier::check_bubblewrap().map_err(|err| err.to_string())?;
    let version = probe(Command::new("/usr/bin/bwrap").arg("--version"))
        .ok_or_else(|| "/usr/bin/bwrap did not run".to_string())?;
    Ok(format!("{}, not setuid", version.trim()))
}

fn python() -> Result<String, String> {
    let text = probe(Command::new("python3").arg("--version"))
        .ok_or_else(|| "python3 did not run".to_string())?;
    let version = text.trim().strip_prefix("Python ").unwrap_or(text.trim());
    if at_least(version, 3, 10) {
        Ok(format!("Python {version}"))
    } else {
        Err(format!("Python {version} is older than 3.10"))
    }
}

fn lean() -> Result<String, String> {
    let elan = env::var_os("ELAN_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(".elan")));
    let mut names: Vec<String> = elan
        .and_then(|dir| fs::read_dir(dir.join("toolchains")).ok())
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.file_name().to_string_lossy().into_owned()))
        .collect();
    names.sort();
    if !names.is_empty() {
        Ok(format!("toolchains: {}", names.join(", ")))
    } else if on_path("lean").is_some() {
        Ok("lean on PATH".to_string())
    } else {
        Err("no Lean toolchain found".to_string())
    }
}

fn tmp() -> Check {
    let text = probe(
        Command::new("df")
            .args(["-h", "--output=fstype,avail,pcent", "--"])
            .arg(env::temp_dir()),
    );
    let row = text.as_deref().and_then(|t| t.lines().nth(1));
    let fields: Vec<&str> = row.unwrap_or_default().split_whitespace().collect();
    let (status, detail) = match fields[..] {
        [kind, free, used] => {
            let full = used.trim_end_matches('%').parse::<u32>().unwrap_or(0) > 85;
            let status = if kind == "tmpfs" && full {
                "warn"
            } else {
                "ok"
            };
            (status, format!("{kind}, {free} free, {used} used"))
        }
        _ => ("warn", "df gave no answer".to_string()),
    };
    Check {
        name: "tmp",
        status,
        required: false,
        detail,
        hint: (status == "warn").then_some("mkdir -p ~/.cache/tmp && export TMPDIR=~/.cache/tmp"),
    }
}

/// All checks, in the order they are reported.
pub fn run() -> Vec<Check> {
    let (python, bwrap, tmp) = thread::scope(|scope| {
        let python = scope.spawn(python);
        let bwrap = scope.spawn(bwrap);
        let tmp = tmp();
        let died = |_| Err("the probe failed".to_string());
        (
            python.join().unwrap_or_else(died),
            bwrap.join().unwrap_or_else(died),
            tmp,
        )
    });
    let flock = on_path("flock")
        .map(|_| "on PATH".to_string())
        .ok_or_else(|| "flock not on PATH".to_string());
    vec![
        check(
            "kernel",
            true,
            kernel(),
            "sudo apt-get dist-upgrade && sudo reboot",
        ),
        check(
            "cgroup-v2",
            true,
            cgroup(),
            "add systemd.unified_cgroup_hierarchy=1 to the kernel command line and reboot",
        ),
        check("bwrap", true, bwrap, "sudo apt-get install bubblewrap"),
        check("flock", true, flock, "sudo apt-get install util-linux"),
        check("python3", true, python, "sudo apt-get install python3"),
        check(
            "lean",
            false,
            lean(),
            "install elan (https://github.com/leanprover/elan), then: elan toolchain install leanprover/lean4:v4.34.1",
        ),
        tmp,
    ]
}

#[cfg(test)]
mod tests {
    use super::at_least;

    #[test]
    fn versions_compare_by_number() {
        assert!(at_least("7.0.0-48-generic", 5, 14));
        assert!(at_least("5.14", 5, 14));
        assert!(!at_least("5.4.0", 5, 14));
        assert!(!at_least("unknown", 5, 14));
        assert!(at_least("3.10.12", 3, 10));
    }
}
