//! Write agent instructions into a project without touching anything that is not ours.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

pub const BEGIN: &str = "<!-- conjection:begin -->";
pub const END: &str = "<!-- conjection:end -->";
const MARKER: &str = "conjection:begin";

const SKILL_HEAD: &str = "---
name: conjection
description: Check Lean 4 proofs with conjection (doctor, verify, grade) before claiming a theorem is proved.
---
";
const CURSOR_HEAD: &str = "---
description: Check Lean 4 proofs with conjection before claiming a theorem is proved
globs: \"**/*.lean\"
alwaysApply: false
---
";
const BODY: &str = "## Checking Lean proofs with conjection

A theorem counts as proved only when `lake comparator` (Lean v4.35.0 or later) exits 0 on a challenge
taken from the upstream statement, not written by the solver. No conjection command accepts a proof.

1. `conjection doctor --json` checks the machine. Exit 3 means something is missing: stop and report the `hint`.
2. `conjection verify Submission.lean --cgroup CGROUP_DIR --lean-root TOOLCHAIN_DIR --json`
   runs one module-mode file in a sandbox. Exit 0 means the process ended cleanly. It is not a proof.
3. `conjection grade --bundle-dir BUNDLE --fc-pin FC_CHECKOUT --target-decl NAME --out grade.json`
   is diagnostic. It always reports FAIL and exits 1; `reason` in grade.json says what it found.
4. `lake comparator --config comparator.json` decides. Exit 0 is accepted, 1 rejected, 2 could not start.
   `conjection receipt` is withdrawn. A PASS from conjection v0.4.0 or earlier does not count.

Every `--json` reply has `schema_version`, `command`, `status` (pass, fail, error) and `exit_code`.
Errors add `error.code` and `error.message`. `verify` adds `outcome`, `elapsed_ms`, `oom_kills` and `input_sha256`.

Exit codes: 0 pass, 1 check failed, 2 usage or configuration error, 3 missing dependency.

Rules that fail closed:

- Never edit the statement being proved.
- Do not use `sorry` or new axioms. Only propext, Classical.choice and Quot.sound are allowed.
- Stop on exit 2 or 3 and report the message. Do not work around it.
- A timeout, a memory kill or a missing tool is a failure, never a pass.
";

fn block() -> String {
    format!("{BEGIN}\n{BODY}{END}")
}

#[derive(Debug)]
pub enum Error {
    /// The request or the project's files do not allow the write.
    Config(String),
    Io(String),
}

#[derive(Debug)]
pub struct Planned {
    /// Relative to the project directory.
    pub path: &'static str,
    /// "create", "update" or "unchanged".
    pub action: &'static str,
    pub content: Vec<u8>,
    target: PathBuf,
}

fn positions(text: &[u8], marker: &str) -> Vec<usize> {
    text.windows(marker.len())
        .enumerate()
        .filter_map(|(i, w)| (w == marker.as_bytes()).then_some(i))
        .collect()
}

/// `existing` with `block` (markers included) added or replaced. Other bytes are kept as they are.
pub fn merge_block(existing: Option<&[u8]>, block: &str) -> Result<Vec<u8>, String> {
    let old = existing.unwrap_or_default();
    let mut out = Vec::new();
    match (&positions(old, BEGIN)[..], &positions(old, END)[..]) {
        ([], []) => {
            out.extend_from_slice(old);
            if !old.is_empty() {
                if !old.ends_with(b"\n") {
                    out.push(b'\n');
                }
                out.push(b'\n');
            }
            out.extend_from_slice(block.as_bytes());
            out.push(b'\n');
        }
        (&[begin], &[end]) if begin < end => {
            out.extend_from_slice(old.get(..begin).unwrap_or_default());
            out.extend_from_slice(block.as_bytes());
            out.extend_from_slice(old.get(end + END.len()..).unwrap_or_default());
        }
        _ => return Err("unbalanced or repeated conjection markers".to_string()),
    }
    Ok(out)
}

fn io_error(path: &str, err: &io::Error) -> Error {
    let text = format!("{path}: {err}");
    match err.kind() {
        // A file where a directory is needed.
        io::ErrorKind::NotADirectory | io::ErrorKind::AlreadyExists => Error::Config(text),
        _ => Error::Io(text),
    }
}

// The real location of `relative` under the canonical `root`, refusing links that leave it.
fn locate(root: &Path, relative: &str) -> Result<PathBuf, Error> {
    let mut at = root.to_path_buf();
    for part in relative.split('/') {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(meta) if meta.file_type().is_symlink() => {
                at = fs::canonicalize(&at)
                    .map_err(|_| Error::Config(format!("{relative}: broken symlink")))?;
                if !at.starts_with(root) {
                    return Err(Error::Config(format!(
                        "{relative}: a symlink leaves the project directory"
                    )));
                }
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(io_error(relative, &err)),
        }
    }
    let inside = at.strip_prefix(root).ok();
    if inside.is_some_and(|p| {
        p.components()
            .any(|c| matches!(c, Component::Normal(name) if name == ".git"))
    }) {
        return Err(Error::Config(format!("{relative}: points into .git")));
    }
    Ok(at)
}

fn plan(root: &Path, relative: &'static str, head: Option<&str>) -> Result<Planned, Error> {
    let target = locate(root, relative)?;
    let existing = match fs::metadata(&target) {
        Ok(meta) if meta.is_file() => {
            Some(fs::read(&target).map_err(|err| io_error(relative, &err))?)
        }
        Ok(_) => return Err(Error::Config(format!("{relative}: not a regular file"))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(io_error(relative, &err)),
    };
    let content = match head {
        // A file of our own, written whole. Without the marker it is someone else's.
        Some(head) => {
            if existing
                .as_deref()
                .is_some_and(|old| positions(old, MARKER).is_empty())
            {
                return Err(Error::Config(format!(
                    "{relative}: exists and was not written by conjection"
                )));
            }
            format!("{head}{}\n", block()).into_bytes()
        }
        None => merge_block(existing.as_deref(), &block())
            .map_err(|message| Error::Config(format!("{relative}: {message}")))?,
    };
    let action = match existing {
        None => "create",
        Some(old) if old == content => "unchanged",
        Some(_) => "update",
    };
    Ok(Planned {
        path: relative,
        action,
        content,
        target,
    })
}

fn write(planned: &Planned, index: usize) -> io::Result<()> {
    let Some(parent) = planned.target.parent() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(".conjection-{}-{index}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = file
        .write_all(&planned.content)
        .and_then(|()| match fs::metadata(&planned.target) {
            Ok(meta) => file.set_permissions(meta.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| fs::rename(&temp, &planned.target));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Plans and, unless `dry_run`, writes the files for `agent` under `dir`.
/// Every target is checked before the first one is written.
pub fn run(agent: &str, dir: &Path, dry_run: bool) -> Result<Vec<Planned>, Error> {
    let targets: [(&'static str, Option<&str>); 3] = [
        (".claude/skills/conjection/SKILL.md", Some(SKILL_HEAD)),
        ("AGENTS.md", None),
        (".cursor/rules/conjection.mdc", Some(CURSOR_HEAD)),
    ];
    let wanted = match agent {
        "claude" => targets.get(0..1),
        "codex" | "opencode" => targets.get(1..2),
        "cursor" => targets.get(2..3),
        "all" => targets.get(..),
        _ => None,
    };
    let wanted = wanted.ok_or_else(|| {
        Error::Config("--agent must be claude, codex, opencode, cursor or all".to_string())
    })?;
    let root = fs::canonicalize(dir).map_err(|err| Error::Config(format!("--dir: {err}")))?;
    if !root.is_dir() {
        return Err(Error::Config("--dir is not a directory".to_string()));
    }
    let planned = wanted
        .iter()
        .map(|&(path, head)| plan(&root, path, head))
        .collect::<Result<Vec<_>, _>>()?;
    for (i, a) in planned.iter().enumerate() {
        if planned.iter().skip(i + 1).any(|b| a.target == b.target) {
            return Err(Error::Config(format!(
                "{}: two targets are the same file",
                a.path
            )));
        }
    }
    if !dry_run {
        for (index, item) in planned.iter().enumerate() {
            if item.action != "unchanged" {
                write(item, index).map_err(|err| io_error(item.path, &err))?;
            }
        }
    }
    Ok(planned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_merge_keeps_other_bytes_and_settles() {
        let new = format!("{BEGIN}\nnew\n{END}");
        let merge = |old: &[u8]| merge_block(Some(old), &new);
        let appended = merge(b"mine \xff").unwrap();
        assert_eq!(appended, [b"mine \xff\n\n", new.as_bytes(), b"\n"].concat());
        assert_eq!(merge(&appended).unwrap(), appended);
        let old = format!("a\r\n{BEGIN}\nold\n{END}\r\nz");
        assert_eq!(
            merge(old.as_bytes()).unwrap(),
            format!("a\r\n{new}\r\nz").into_bytes()
        );
        for bad in [
            BEGIN.to_string(),
            END.to_string(),
            format!("{END}{BEGIN}"),
            format!("{new}{new}"),
        ] {
            assert!(merge(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn templates_are_short_and_marked() {
        for head in [SKILL_HEAD, CURSOR_HEAD] {
            let text = format!("{head}{}\n", block());
            assert!(text.lines().count() < 60);
            assert!(text.contains(MARKER));
        }
    }
}
