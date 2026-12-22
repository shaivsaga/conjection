//! A fresh leaf below an existing, delegated cgroup v2 domain.
//! No controller or limit on the parent is changed.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const MOUNT: &str = "/sys/fs/cgroup";
const DRAIN_LIMIT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(5);

pub struct Scope {
    path: PathBuf,
    removed: bool,
}

fn validate_parent(path: &Path, kind: &str, enabled: &str) -> io::Result<()> {
    let mount = Path::new(MOUNT);
    if path == mount || !path.starts_with(mount) || kind.trim() != "domain" {
        return Err(io::Error::other("expected a delegated cgroup v2 domain"));
    }
    for needed in ["memory", "pids", "cpu"] {
        if !enabled.split_whitespace().any(|name| name == needed) {
            return Err(io::Error::other(format!(
                "parent lacks the {needed} controller in cgroup.subtree_control"
            )));
        }
    }
    Ok(())
}

/// Canonical form of a parent that is a delegated domain with the needed controllers.
pub fn check_parent(parent: &Path) -> io::Result<PathBuf> {
    let parent = parent.canonicalize()?;
    validate_parent(
        &parent,
        &fs::read_to_string(parent.join("cgroup.type"))?,
        &fs::read_to_string(parent.join("cgroup.subtree_control"))?,
    )?;
    Ok(parent)
}

// Control files must already exist. Never create a substitute on another filesystem.
fn write_control(path: &Path, value: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).open(path)?;
    file.write_all(value.as_bytes())
}

fn counter(text: &str, name: &str) -> io::Result<u64> {
    let mut matches = text.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        (fields.next() == Some(name)).then_some(fields)
    });
    let error = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "missing or invalid cgroup counter",
        )
    };
    let mut fields = matches.next().ok_or_else(error)?;
    let value = fields
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(error)?;
    if fields.next().is_some() || matches.next().is_some() {
        return Err(error());
    }
    Ok(value)
}

fn contains_pid(text: &str, pid: u32) -> bool {
    text.lines().any(|s| s.trim().parse::<u32>() == Ok(pid))
}

pub fn check_membership(leaf: &Path, pid: u32) -> io::Result<()> {
    let leaf = leaf.canonicalize()?;
    let owner = leaf
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("lean-check-"))
        .and_then(|n| n.parse::<u32>().ok());
    if !leaf.starts_with(MOUNT)
        || owner.is_none()
        || !contains_pid(&fs::read_to_string(leaf.join("cgroup.procs"))?, pid)
    {
        return Err(io::Error::other("worker placement could not be confirmed"));
    }
    Ok(())
}

impl Scope {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn create(parent: &Path, memory_bytes: u64) -> io::Result<Self> {
        let parent = check_parent(parent)?;
        let path = parent.join(format!("lean-check-{}", std::process::id()));
        // An existing name might be a stale scope. Never adopt it or modify its limits.
        fs::create_dir(&path)?;
        let scope = Self {
            path,
            removed: false,
        };
        scope.configure(memory_bytes)?;
        Ok(scope)
    }

    fn set(&self, key: &str, value: &str) -> io::Result<()> {
        let path = self.path.join(key);
        write_control(&path, value)?;
        let actual = fs::read_to_string(path)?;
        if actual.trim() != value {
            return Err(io::Error::other(format!("unexpected readback for {key}")));
        }
        Ok(())
    }

    fn configure(&self, memory_bytes: u64) -> io::Result<()> {
        self.set("memory.max", &memory_bytes.to_string())?;
        self.set("memory.swap.max", "0")?;
        self.set("memory.oom.group", "1")?;
        self.set("pids.max", "64")?;
        self.set("cpu.max", "100000 100000")?;
        if self.oom_kills()? != 0 || self.populated()? {
            return Err(io::Error::other("expected an empty, unused cgroup"));
        }
        // Exercise the kill control on the empty leaf before admitting a process.
        self.kill()
    }

    pub fn attach(&self, pid: u32) -> io::Result<()> {
        let path = self.path.join("cgroup.procs");
        write_control(&path, &pid.to_string())?;
        check_membership(&self.path, pid)
    }

    fn oom_kills(&self) -> io::Result<u64> {
        counter(
            &fs::read_to_string(self.path.join("memory.events.local"))?,
            "oom_kill",
        )
    }

    fn populated(&self) -> io::Result<bool> {
        match counter(
            &fs::read_to_string(self.path.join("cgroup.events"))?,
            "populated",
        )? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(io::Error::other("invalid cgroup population state")),
        }
    }

    pub fn kill(&self) -> io::Result<()> {
        write_control(&self.path.join("cgroup.kill"), "1")
    }

    pub fn finish(mut self) -> io::Result<u64> {
        self.kill()?;
        let start = Instant::now();
        while self.populated()? {
            if start.elapsed() >= DRAIN_LIMIT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "cgroup did not drain",
                ));
            }
            thread::sleep(POLL);
        }
        let kills = self.oom_kills()?;
        fs::remove_dir(&self.path)?;
        self.removed = true;
        Ok(kills)
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if !self.removed {
            let _ = self.kill();
            let _ = fs::remove_dir(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_kernel_counter_name_matters() {
        let text = "low 0\nhigh 4\noom 2\noom_kill 1\noom_group_kill 0\n";
        assert_eq!(counter(text, "oom_kill").unwrap(), 1);
        assert_eq!(counter("populated 0\nfrozen 1\n", "populated").unwrap(), 0);
    }

    #[test]
    fn missing_ambiguous_or_damaged_counters_fail_closed() {
        for bad in [
            "",
            "oom 2",
            "oom_kill",
            "oom_kill -1",
            "oom_kill 2 x",
            "oom_kill 0\noom_kill 1",
        ] {
            assert!(counter(bad, "oom_kill").is_err());
        }
    }

    #[test]
    fn placement_requires_a_whole_pid() {
        assert!(contains_pid("100\n42\n", 42));
        assert!(!contains_pid("142\n420\n", 42));
        assert!(!contains_pid("", 42));
    }

    #[test]
    fn only_delegated_domains_with_all_controllers_qualify() {
        let good = Path::new("/sys/fs/cgroup/checks");
        let enabled = "io memory cpu pids\n";
        assert!(validate_parent(good, "domain\n", enabled).is_ok());
        for invalid in [MOUNT, "/sys/fs/cgroup-other", "/tmp/checks"] {
            assert!(validate_parent(Path::new(invalid), "domain", enabled).is_err());
        }
        assert!(validate_parent(good, "threaded", enabled).is_err());
        for missing in [
            "memory pids",
            "cpu pids",
            "cpu memory",
            "cpu memory pids_extra",
        ] {
            assert!(validate_parent(good, "domain", missing).is_err());
        }
    }
}
