//! Repository rules that prose cannot enforce: a port of lean-aci/audit_tree.py with the same
//! patterns, rules, finding text and order. Findings never quote matched text.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread;

use crate::regex::{Regex, TooComplex, IGNORE_CASE, MULTILINE};
use crate::sha256;

const SUMS: &str = "SHA256SUMS.txt";

// The pattern text is the same as in lean-aci/audit_tree.py. A test compares them.
const PRIVATE_PATH: &str =
    r#"/(?:home|Users|root|mnt|run/user)/[\w\x80-\U0010ffff.-]|[a-z]:\\Users\\"#;
const EMAIL: &str =
    r#"[\w\x80-\U0010ffff.%+-]@[\w\x80-\U0010ffff-]+(?:\.[\w\x80-\U0010ffff-]+)*\.[a-z]{2,}"#;
const NETWORK: &str = r#"(?<![\d.])(?!127\.0\.0\.1(?![\d.]))(?:\d{1,3}\.){3}\d{1,3}(?![\d.])|\.(?:internal|intranet|localdomain|corp|lan)\b"#;
const CREDENTIAL: &str = r#"-----BEGIN [A-Z0-9 ]*PRIVATE KEY|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b|\b(?:gh[pousr]_|github_pat_|glpat-|sk-|xox[baprs]-)[\w-]{16,}|\beyJ[\w-]+\.[\w-]+\.[\w-]+"#;
const ARTIFACT: &str = concat!(
    r#"(?:^|/)(?:target|__pycache__|scratch|checks)/|\.(?:olean|pyc|log|jsonl)$"#,
    r#"|(?:^|/)(?:attestation\.json|RECEIPT\.md|lean-credit\.md|\.env[^/]*)$"#
);
const SUBJECT: &str =
    r#"(?:build|chore|ci|docs|feat|fix|perf|refactor|revert|style|test)(?:\([\w./-]+\))?!?: \S.*"#;
const LINK: &str = r#"\]\((?!https?:|#)([^)#\s]+)"#;
const FLAG: &str = r#"(?<![\w-])--[a-z][\w-]+"#;
const EXPORT: &str = r#"^export (\w+)"#;
const REMOTE: &str = r#"(?:https?:)?//(?!www\.w3\.org/2000/svg)[\w-]+\.\w"#;
const VARIABLE: &str = r#"\bCONJECTION_[A-Z_]+\b"#;
const IN_TREE: &str = r#"[\w-]+ = \{ path = "([\w./-]+)" \}"#;
const RELEASED: &str = r#"(?ma)^## \[(\d+\.\d+\.\d+)\]"#;
const SHOWN: &str = r#"(?a)\*\*v(\d+\.\d+\.\d+)\b"#;

const FOREIGN_FLAGS: [&str; 7] = [
    "--all-targets",
    "--git",
    "--locked",
    "--offline",
    "--path",
    "--release",
    "--workspace",
];
const ADR_SECTIONS: [&str; 5] = [
    "## Status",
    "## Context",
    "## Decision",
    "## Positive consequences",
    "## Negative consequences",
];

// The same set as STDLIB in lean-aci/audit_tree.py. A test compares them.
const STDLIB: &str = "__future__ abc antigravity argparse array ast asyncio atexit base64 bdb \
binascii bisect builtins bz2 cProfile calendar cmath cmd code codecs codeop collections colorsys \
compileall concurrent configparser contextlib contextvars copy copyreg csv ctypes curses \
dataclasses datetime dbm decimal difflib dis doctest email encodings ensurepip enum errno \
faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc genericpath getopt \
getpass gettext glob graphlib grp gzip hashlib heapq hmac html http idlelib imaplib importlib \
inspect io ipaddress itertools json keyword linecache locale logging lzma mailbox marshal math \
mimetypes mmap modulefinder msvcrt multiprocessing netrc nt ntpath nturl2path numbers opcode \
operator optparse os pathlib pdb pickle pickletools pkgutil platform plistlib poplib posix \
posixpath pprint profile pstats pty pwd py_compile pyclbr pydoc pydoc_data pyexpat queue quopri \
random re readline reprlib resource rlcompleter runpy sched secrets select selectors shelve \
shlex shutil signal site smtplib socket socketserver sqlite3 sre_compile sre_constants sre_parse \
ssl stat statistics string stringprep struct subprocess symtable sys sysconfig syslog tabnanny \
tarfile tempfile termios textwrap this threading time timeit tkinter token tokenize trace \
traceback tracemalloc tty turtle turtledemo types typing unicodedata unittest urllib uuid venv \
warnings wave weakref webbrowser winreg winsound wsgiref xml xmlrpc zipapp zipfile zipimport \
zlib zoneinfo";

struct Patterns {
    /// Rule name and pattern, in the order of the Python table.
    leaks: [(&'static str, Regex); 4],
    artifact: Regex,
    subject: Regex,
    link: Regex,
    flag: Regex,
    export: Regex,
    remote: Regex,
    variable: Regex,
    in_tree: Regex,
    released: Regex,
    shown: Regex,
}

fn compile(pattern: &str, flags: u32) -> Regex {
    // Only the constants above are compiled here; the unit tests compile all of them.
    Regex::new(pattern, flags).expect("built-in pattern")
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        leaks: [
            ("private-path", compile(PRIVATE_PATH, IGNORE_CASE)),
            ("email", compile(EMAIL, IGNORE_CASE)),
            ("network", compile(NETWORK, IGNORE_CASE)),
            ("credential", compile(CREDENTIAL, IGNORE_CASE)),
        ],
        artifact: compile(ARTIFACT, 0),
        subject: compile(SUBJECT, 0),
        link: compile(LINK, 0),
        flag: compile(FLAG, 0),
        export: compile(EXPORT, MULTILINE),
        remote: compile(REMOTE, IGNORE_CASE),
        variable: compile(VARIABLE, 0),
        in_tree: compile(IN_TREE, 0),
        released: compile(RELEASED, 0),
        shown: compile(SHOWN, 0),
    })
}

/// Which leak rules could match this line, in table order. One pass over the bytes that every match
/// must contain, so most lines never reach the matcher. It may say yes too often, never no wrongly.
fn suspects(line: &[u8]) -> [bool; 4] {
    let starts = |at: usize, words: &[&str]| {
        let rest = line.get(at..).unwrap_or_default();
        words.iter().any(|w| {
            rest.get(..w.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(w.as_bytes()))
        })
    };
    let ends = |at: usize, words: &[&str]| {
        words.iter().any(|w| {
            at.checked_sub(w.len())
                .is_some_and(|from| starts(from, &[w]))
        })
    };
    let [mut path, mut email, mut network, mut credential] = [false; 4];
    let mut dots = 0;
    for (i, &b) in line.iter().enumerate() {
        match b {
            b'/' => path |= starts(i, &["/home/", "/users/", "/root/", "/mnt/", "/run/user/"]),
            b'\\' => path |= starts(i, &["\\users\\"]),
            b'@' => email = true,
            b'.' => {
                // An IPv4 address holds three dots before a digit; a decimal holds one.
                dots += usize::from(line.get(i + 1).is_some_and(u8::is_ascii_digit));
                network |= dots >= 3
                    || starts(
                        i,
                        &[
                            concat!(".", "internal"),
                            concat!(".", "intranet"),
                            concat!(".", "localdomain"),
                            concat!(".", "corp"),
                            concat!(".", "lan"),
                        ],
                    );
            }
            b'-' => {
                credential |= starts(i, &["-----begin"])
                    || ends(i, &["sk", "glpat"])
                    || i.checked_sub(4).is_some_and(|from| starts(from, &["xox"]));
            }
            b'_' => {
                credential |= ends(i, &["github_pat"])
                    || i.checked_sub(3).is_some_and(|from| starts(from, &["gh"]));
            }
            b'i' | b'I' => credential |= starts(i, &["ia"]) && ends(i, &["ak", "as"]),
            b'j' | b'J' => credential |= ends(i, &["ey"]),
            _ => {}
        }
    }
    [path, email, network, credential]
}

/// Lines as Python's `str.splitlines` counts them.
fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest.char_indices().find(|&(_, c)| {
            matches!(
                c,
                '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'
                    ..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
            )
        });
        let Some((at, c)) = end else {
            return Some(std::mem::take(&mut rest));
        };
        let (line, tail) = rest.split_at(at);
        let skip = if tail.starts_with("\r\n") {
            2
        } else {
            c.len_utf8()
        };
        rest = tail.get(skip..).unwrap_or_default();
        Some(line)
    })
}

/// `work` over every item on scoped threads; results keep the order of `items`.
fn parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
        .min(items.len());
    let next = AtomicUsize::new(0);
    let take = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(i) else {
                return done;
            };
            done.push((i, work(item)));
        }
    };
    let mut results: Vec<(usize, R)> = thread::scope(|scope| {
        let workers: Vec<_> = (1..threads)
            .filter_map(|_| thread::Builder::new().spawn_scoped(scope, take).ok())
            .collect();
        let mut all = take();
        for worker in workers {
            match worker.join() {
                Ok(done) => all.extend(done),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        all
    });
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

struct Scanned {
    digest: String,
    findings: Vec<String>,
}

fn scan(name: &str, raw: &[u8]) -> Scanned {
    let p = patterns();
    let mut findings = Vec::new();
    let too_complex = |f: &mut Vec<String>| f.push(format!("regex-limit {name}"));
    match p.artifact.is_match(name) {
        Ok(true) => findings.push(format!("artifact {name}")),
        Ok(false) => {}
        Err(TooComplex) => too_complex(&mut findings),
    }
    match std::str::from_utf8(raw) {
        Err(_) => findings.push(format!("encoding {name}")),
        Ok(body) => {
            for (number, line) in split_lines(body).enumerate() {
                for ((rule, pattern), suspect) in p.leaks.iter().zip(suspects(line.as_bytes())) {
                    if !suspect {
                        continue;
                    }
                    match pattern.is_match(line) {
                        Ok(true) => findings.push(format!("{rule} {name} line {}", number + 1)),
                        Ok(false) => {}
                        Err(TooComplex) => {
                            findings.push(format!("regex-limit {name} line {}", number + 1));
                        }
                    }
                }
            }
            let asset = [".html", ".css", ".js", ".svg"]
                .iter()
                .any(|end| name.ends_with(end));
            if asset && body.contains("//") {
                match p.remote.is_match(body) {
                    Ok(true) => findings.push(format!("remote-asset {name}")),
                    Ok(false) => {}
                    Err(TooComplex) => too_complex(&mut findings),
                }
            }
        }
    }
    Scanned {
        digest: sha256::hex(raw),
        findings,
    }
}

fn skip_blank(source: &[u8], mut i: usize) -> usize {
    loop {
        match source.get(i..).unwrap_or_default() {
            [b' ' | b'\t' | b'\x0c', ..] => i += 1,
            [b'\\', b'\r', b'\n', ..] => i += 3,
            [b'\\', b'\n' | b'\r', ..] => i += 2,
            _ => return i,
        }
    }
}

fn word_end(source: &[u8], mut i: usize) -> usize {
    while source
        .get(i)
        .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80)
    {
        i += 1;
    }
    i
}

fn text_of(source: &[u8], from: usize, to: usize) -> String {
    String::from_utf8_lossy(source.get(from..to).unwrap_or_default()).into_owned()
}

/// Index past the string literal whose quote is at `i`.
fn skip_string(source: &[u8], i: usize) -> usize {
    let Some(&quote) = source.get(i) else {
        return source.len();
    };
    let closing = [quote; 3];
    let triple = source.get(i..).is_some_and(|r| r.starts_with(&closing));
    let size = if triple { 3 } else { 1 };
    let end = closing.get(..size).unwrap_or_default();
    let mut i = i + size;
    while let Some(&b) = source.get(i) {
        if b == b'\\' {
            i += 2;
        } else if source.get(i..).is_some_and(|r| r.starts_with(end)) {
            return i + size;
        } else if !triple && b == b'\n' {
            return i;
        } else {
            i += 1;
        }
    }
    source.len()
}

// Top names of `import a.b as c, d`, reading from just past `import`.
fn import_names(source: &[u8], mut i: usize, found: &mut BTreeSet<String>) -> usize {
    loop {
        i = skip_blank(source, i);
        let end = word_end(source, i);
        if end == i {
            return i;
        }
        found.insert(text_of(source, i, end));
        i = skip_blank(source, end);
        while source.get(i) == Some(&b'.') {
            i = skip_blank(source, word_end(source, skip_blank(source, i + 1)));
        }
        let alias = word_end(source, i);
        if source.get(i..alias) == Some(b"as".as_slice()) {
            i = skip_blank(source, word_end(source, skip_blank(source, alias)));
        }
        if source.get(i) != Some(&b',') {
            return i;
        }
        i += 1;
    }
}

/// Top-level names of every absolute import, found without parsing Python: only comments,
/// strings, brackets and statement starts are tracked.
// shortcut: an f-string that reuses its own quote inside braces is read as two strings;
// parse f-string braces if such a file ever hides or invents an import.
pub fn python_imports(source: &str) -> BTreeSet<String> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source).as_bytes();
    let mut found = BTreeSet::new();
    let (mut i, mut depth, mut start) = (0, 0usize, true);
    while let Some(&b) = source.get(i) {
        match b {
            b'#' => {
                while source.get(i).is_some_and(|&b| b != b'\n' && b != b'\r') {
                    i += 1;
                }
            }
            b' ' | b'\t' | b'\x0c' | b'\\' => i = skip_blank(source, i).max(i + 1),
            b'\n' | b'\r' => {
                start |= depth == 0;
                i += 1;
            }
            b';' | b':' => {
                start = depth == 0;
                i += 1;
            }
            b'"' | b'\'' => {
                i = skip_string(source, i);
                start = false;
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                start = false;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                start = false;
                i += 1;
            }
            _ => {
                let end = word_end(source, i);
                if end == i {
                    start = false;
                    i += 1;
                    continue;
                }
                let word = source.get(i..end).unwrap_or_default();
                let prefix = word.len() <= 2 && word.iter().all(|c| b"rRbBuUfFtT".contains(c));
                let statement = std::mem::replace(&mut start, false);
                i = end;
                if prefix && matches!(source.get(end), Some(b'"' | b'\'')) {
                    i = skip_string(source, end);
                } else if statement && word == b"import" {
                    i = import_names(source, end, &mut found);
                } else if statement && word == b"from" {
                    let at = skip_blank(source, end);
                    let name = word_end(source, at);
                    if name > at {
                        found.insert(text_of(source, at, name));
                    }
                    // Past the module path, so its `import` list is not read as statements.
                    i = name;
                }
            }
        }
    }
    found
}

/// Repository path a relative link in file `name` points to, or `None` if it leaves the repository.
fn resolve(name: &str, link: &str) -> Option<String> {
    let mut base: Vec<&str> = name.split('/').collect();
    base.pop();
    let mut parts = Vec::new();
    for part in base.into_iter().chain(link.split('/')) {
        match part {
            ".." => {
                parts.pop()?;
            }
            "" | "." => {}
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn check_manifest(
    files: &BTreeMap<String, Vec<u8>>,
    name: &str,
    body: &str,
    found: &mut Vec<String>,
) {
    let mut starts = vec![0];
    starts.extend(body.match_indices("\n[").map(|(i, _)| i + 1));
    starts.push(body.len());
    // A dependency table may name crates of this repository and nothing else.
    for pair in starts.windows(2) {
        let &[from, to] = pair else { continue };
        let table = body.get(from..to).unwrap_or_default();
        let (header, rest) = table.split_once('\n').unwrap_or((table, ""));
        if !header.contains("dependencies") {
            continue;
        }
        let in_tree = |line: &str| {
            let groups = patterns().in_tree.full_captures(line).ok().flatten();
            groups
                .and_then(|g| g.get(1).copied().flatten())
                .and_then(|(s, e)| line.get(s..e))
                .and_then(|own| resolve(name, &format!("{own}/Cargo.toml")))
                .is_some_and(|path| files.contains_key(&path))
        };
        let mut entries = rest
            .split('\n')
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'));
        if header.contains('.') || !entries.all(in_tree) {
            found.push(format!("dependency {name} {header}"));
        }
    }
    if !body
        .split('\n')
        .any(|line| line == "unsafe_code = \"forbid\"")
    {
        found.push(format!("lint-policy {name}"));
    }
}

/// Every `--flag` the code spells out: from each `--` to the end of its word.
// shortcut: flags over 256 bytes are left out, so a document naming one is reported; the limit
// keeps a file full of dashes from costing quadratic time.
fn defined_flags(code: &str) -> HashSet<&str> {
    code.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .filter(|word| word.contains("--"))
        .flat_map(|word| (0..word.len()).filter_map(move |i| word.get(i..)))
        .filter(|tail| tail.len() <= 256 && tail.starts_with("--"))
        .collect()
}

fn check_markdown(
    files: &BTreeMap<String, Vec<u8>>,
    code: &str,
    defined: &HashSet<&str>,
    name: &str,
    body: &str,
    found: &mut Vec<String>,
) -> Result<(), TooComplex> {
    let p = patterns();
    for link in p.link.find_all(body)? {
        if !resolve(name, link).is_some_and(|path| files.contains_key(&path)) {
            found.push(format!("dead-link {name} to {link}"));
        }
    }
    let flags: BTreeSet<&str> = p.flag.find_all(body)?.into_iter().collect();
    for flag in flags {
        if !FOREIGN_FLAGS.contains(&flag) && !defined.contains(flag) {
            found.push(format!("unknown-flag {name} {flag}"));
        }
    }
    let mut variables: BTreeSet<&str> = p.export.find_all(body)?.into_iter().collect();
    variables.extend(p.variable.find_all(body)?);
    for var in variables {
        if !code.contains(&format!("environ.get('{var}'"))
            && !code.contains(&format!("var_os(\"{var}\")"))
        {
            found.push(format!("unread-variable {name} {var}"));
        }
    }
    if name.contains("/adrs/") {
        for part in ADR_SECTIONS {
            if !body.contains(&format!("\n{part}\n")) {
                found.push(format!("adr {name} lacks {part}"));
            }
        }
    }
    Ok(())
}

fn first_group<'t>(pattern: &Regex, text: &'t str) -> Option<&'t str> {
    let groups = pattern.captures_at(text, 0).ok().flatten()?;
    let (start, end) = groups.get(1).copied().flatten()?;
    text.get(start..end)
}

/// Map of repository path to bytes in, sorted finding strings out.
pub fn audit(files: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let entries: Vec<(&String, &Vec<u8>)> = files.iter().collect();
    let scanned = parallel(&entries, |(name, raw)| scan(name, raw));
    let mut found = Vec::new();
    let mut sums = String::new();
    for ((name, _), file) in entries.iter().zip(scanned) {
        found.extend(file.findings);
        if name.as_str() != SUMS {
            sums += &format!("{}  {name}\n", file.digest);
        }
    }
    if files.get(SUMS).map(Vec::as_slice) != Some(sums.as_bytes()) {
        found.push(format!(
            "checksum {SUMS} is stale, run audit_tree.py --write-checksums"
        ));
    }

    let text: Vec<(&str, &str)> = entries
        .iter()
        .filter_map(|(name, raw)| Some((name.as_str(), std::str::from_utf8(raw).ok()?)))
        .collect();
    let python = || text.iter().filter(|(name, _)| name.ends_with(".py"));
    let local: BTreeSet<&str> = python()
        .map(|&(name, _)| {
            let base = name.rsplit('/').next().unwrap_or(name);
            match base.rsplit_once('.') {
                Some((stem, _)) if !stem.is_empty() => stem,
                _ => base,
            }
        })
        .collect();
    let stdlib: BTreeSet<&str> = STDLIB.split_whitespace().collect();
    for &(name, body) in python() {
        for module in python_imports(body) {
            if !stdlib.contains(module.as_str()) && !local.contains(module.as_str()) {
                found.push(format!("dependency {name} imports {module}"));
            }
        }
    }
    for &(name, body) in &text {
        if name.ends_with("Cargo.toml") {
            check_manifest(files, name, body, &mut found);
        }
    }

    let code: Vec<&str> = text
        .iter()
        .filter(|&&(n, _)| {
            (n.ends_with(".py") || n.ends_with(".rs"))
                && !n.contains("test_")
                && !n.starts_with("tests/")
                && !matches!(n, "lean-aci/audit_tree.py" | "src/audit.rs")
        })
        .map(|&(_, body)| body)
        .collect();
    let code = code.join("\n");
    let defined = defined_flags(&code);
    for &(name, body) in &text {
        if name.ends_with(".md")
            && check_markdown(files, &code, &defined, name, body, &mut found).is_err()
        {
            found.push(format!("regex-limit {name}"));
        }
    }
    let version = |file: &str, pattern: &Regex| {
        let body = text.iter().find(|(name, _)| *name == file)?.1;
        first_group(pattern, body)
    };
    let released = version("CHANGELOG.md", &patterns().released);
    if released.is_none() || released != version("README.md", &patterns().shown) {
        found.push("version README.md and CHANGELOG.md disagree".to_string());
    }
    found.sort();
    found
}

#[derive(Debug)]
pub enum Error {
    GitMissing,
    /// git could not read the path as a work tree.
    NotWorkTree(String),
    Io(String),
}

// The repository under audit is untrusted: none of its settings may start a program.
fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let output = Command::new("git")
        .args(["-c", "core.fsmonitor=false"])
        .args(["-c", "log.showSignature=false"])
        .args(["-c", "protocol.allow=never"])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => Error::GitMissing,
            _ => Error::Io(format!("cannot run git: {err}")),
        })?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let line = text.lines().next().unwrap_or("git failed");
        return Err(Error::NotWorkTree(line.to_string()));
    }
    Ok(output.stdout)
}

// Whether a directory between `root` and the file is a symlink, which reading would follow.
fn through_link(root: &Path, name: &Path, clean: &mut BTreeSet<PathBuf>) -> bool {
    let mut dir = root.to_path_buf();
    for part in name.parent().into_iter().flat_map(Path::components) {
        dir.push(part);
        if clean.contains(&dir) {
            continue;
        }
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
        clean.insert(dir.clone());
    }
    false
}

/// Files of a work tree and the `symlink` findings.
pub type Tree = (BTreeMap<String, Vec<u8>>, Vec<String>);

// Every file of the work tree around `dir`, relative to its root.
fn list(dir: &Path) -> Result<Vec<u8>, Error> {
    git(
        dir,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--full-name",
            ":/",
        ],
    )
}

/// Tracked and untracked, not ignored, files. Symlinks are reported and never followed.
pub fn tree(root: &Path) -> Result<Tree, Error> {
    read_tree(root, &list(root)?)
}

fn read_tree(root: &Path, listing: &[u8]) -> Result<Tree, Error> {
    let mut found = Vec::new();
    let mut wanted = Vec::new();
    let mut clean = BTreeSet::new();
    for raw in listing.split(|&b| b == 0).filter(|raw| !raw.is_empty()) {
        let relative = Path::new(OsStr::from_bytes(raw));
        let name = String::from_utf8_lossy(raw).into_owned();
        let path = root.join(relative);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || through_link(root, relative, &mut clean) {
            found.push(format!("symlink {name}"));
        } else if meta.is_file() {
            wanted.push((name, path));
        }
    }
    let contents = parallel(&wanted, |(_, path)| fs::read(path));
    let mut files = BTreeMap::new();
    for ((name, _), content) in wanted.into_iter().zip(contents) {
        let bytes = content.map_err(|err| Error::Io(format!("cannot read {name}: {err}")))?;
        files.insert(name, bytes);
    }
    Ok((files, found))
}

pub struct Audit {
    pub files: usize,
    pub bytes: u64,
    /// In the order audit_tree.py prints them.
    pub findings: Vec<String>,
}

/// Audits the work tree that contains `path`, as `audit_tree.py --root` does.
pub fn run(path: &Path) -> Result<Audit, Error> {
    // Three git processes, side by side: each costs milliseconds.
    let (top, listing, subject) = thread::scope(|scope| {
        let top = scope.spawn(|| git(path, &["rev-parse", "--show-toplevel"]));
        let subject =
            scope.spawn(|| git(path, &["log", "-1", "--no-show-signature", "--format=%s"]));
        let listing = list(path);
        (top.join(), listing, subject.join())
    });
    let top = top.unwrap_or_else(|_| Err(Error::Io("git thread failed".to_string())))?;
    let top = top.strip_suffix(b"\n").unwrap_or(&top);
    let (files, mut findings) = read_tree(Path::new(OsStr::from_bytes(top)), &listing?)?;
    // A repository without commits has no subject, which fails the rule.
    let conventional = matches!(subject, Ok(Ok(line)) if patterns()
        .subject
        .full_captures(String::from_utf8_lossy(&line).trim())
        .is_ok_and(|m| m.is_some()));
    if !conventional {
        findings.push("commit-subject HEAD is not a Conventional Commit".to_string());
    }
    findings.extend(audit(&files));
    Ok(Audit {
        files: files.len(),
        bytes: files.values().map(|v| v.len() as u64).sum(),
        findings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_are_read_from_statements_only() {
        let source = concat!(
            "import os, a.b as c\n",
            "from d.e import (f,\n  g)\n",
            "from . import h\n",
            "from .i import j\n",
            "# import k\n",
            "x = 'import l'; import m\n",
            "y = \"\"\"\nimport n\n\"\"\"\n",
            "z = rb'\\'import o'\n",
            "try: import p\nexcept ImportError: pass\n",
            "def q():\n    yield from r\n",
            "s = [\n    1]; t = {u: 2}\n",
            "import \\\n    v\r\n",
        );
        let found: Vec<String> = python_imports(source).into_iter().collect();
        assert_eq!(found, ["a", "d", "m", "os", "p", "v"]);
    }

    #[test]
    fn leak_rules_and_line_numbers() {
        // Built from pieces so this file passes its own audit.
        let body = format!(
            "clean\x0c{}\r\nmail a@{}\u{2028}host 10.0.{}\nkey AKIA{}\n",
            concat!("/ho", "me/someone"),
            "example.org",
            "0.1",
            "A".repeat(16)
        );
        let files = BTreeMap::from([("x.txt".to_string(), body.into_bytes())]);
        let found = audit(&files);
        for wanted in [
            "private-path x.txt line 2",
            "email x.txt line 3",
            "network x.txt line 4",
            "credential x.txt line 5",
        ] {
            assert!(found.contains(&wanted.to_string()), "{wanted}: {found:?}");
        }
    }

    #[test]
    fn built_in_patterns_compile_and_links_resolve() {
        patterns();
        assert_eq!(resolve("a/b.md", "../c"), Some("c".to_string()));
        assert_eq!(resolve("b.md", "../c"), None);
    }
}
