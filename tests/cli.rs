//! The command line: exit codes, --json, init, completions, the Python bridge.
//! Nothing here passes real arguments to grade, receipt or packet: the tools are fakes.
#![forbid(unsafe_code)]

mod common;

use common::{cases, hex, python, Rng, Scratch};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SEED: u64 = 0xC11;
const BEGIN: &str = "<!-- conjection:begin -->";
const END: &str = "<!-- conjection:end -->";
const BRIDGE: [(&str, &str); 3] = [
    ("grade", "grader.py"),
    ("receipt", "receipt_pack.py"),
    ("packet", "packet.py"),
];

const FAKE_TOOL: &str = r#"import os, signal, sys
# ACCEPTANCE_WITHDRAWN
print('ARGV', '\x1f'.join(os.fsencode(a).hex() for a in sys.argv[1:]))
print('NAME', os.path.basename(__file__))
print('PYC', os.environ.get('PYTHONPYCACHEPREFIX', ''))
print('to stderr', file=sys.stderr)
for a in sys.argv[1:]:
    if a.startswith('exit='):
        sys.exit(int(a[5:]))
    if a == 'die':
        sys.stdout.flush()
        os.kill(os.getpid(), signal.SIGKILL)
"#;

/// An isolated HOME with fake lean, lake and elan first on PATH.
struct World {
    scratch: Scratch,
    tools: PathBuf,
    marker: PathBuf,
    cwd: PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        let scratch = Scratch::new(name);
        let root = scratch.path().to_path_buf();
        let marker = root.join("lean-was-run");
        let tools = root.join("tools");
        let cwd = root.join("a/b/c");
        for dir in [
            "tools",
            "a/b/c",
            "bin",
            "home/.elan/toolchains/fake/bin",
            "home/.elan/bin",
            "lean/bin",
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for (_, script) in BRIDGE {
            std::fs::write(tools.join(script), FAKE_TOOL).unwrap();
        }
        let fake = format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\n", marker.display());
        for dir in [
            "bin",
            "home/.elan/toolchains/fake/bin",
            "home/.elan/bin",
            "lean/bin",
        ] {
            for program in ["lean", "lake", "elan", "leanc"] {
                let path = root.join(dir).join(program);
                std::fs::write(&path, &fake).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        World {
            scratch,
            tools,
            marker,
            cwd,
        }
    }

    fn root(&self) -> &Path {
        self.scratch.path()
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_conjection"));
        let path = std::env::var("PATH").unwrap();
        command
            .current_dir(&self.cwd)
            .env_clear()
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .env("HOME", self.root().join("home"))
            .env("TMPDIR", self.root())
            // A bug that ignores --tools-dir must still land on the fakes, never on the real grader.
            .env("CONJECTION_HOME", self.root().join("nowhere"));
        command
    }

    fn assert_no_lean_ran(&self) {
        let ran = std::fs::read_to_string(&self.marker).unwrap_or_default();
        assert!(ran.is_empty(), "a Lean tool was executed: {ran}");
    }
}

struct Ran {
    code: Option<i32>,
    signal: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    killed: bool,
}

/// Run with a deadline: `ui` with valid arguments serves until it is stopped.
fn run(mut command: Command, stdin: &[u8], limit: Duration) -> Ran {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let bytes = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = input.write_all(&bytes);
    });
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let started = Instant::now();
    let mut killed = false;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > limit {
            killed = true;
            let _ = child.kill();
            break child.wait().unwrap();
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    writer.join().unwrap();
    Ran {
        code: status.code(),
        signal: status.signal(),
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
        killed,
    }
}

/// Every collected --json stdout must be one object and a newline with the common fields.
fn check_json(samples: &[(String, i32, Vec<u8>)]) {
    let wire: String = samples
        .iter()
        .map(|(_, code, out)| format!("{code} {}\n", hex(out)))
        .collect();
    let answer = python(
        r#"
import json, sys
def pairs(items):
    d = dict(items)
    assert len(d) == len(items), 'duplicate key'
    return d
def constant(name):
    raise ValueError(name)
for line in sys.stdin:
    code, _, body = line.rstrip('\n').partition(' ')
    try:
        text = bytes.fromhex(body).decode()
        assert text.endswith('\n') and text.count('\n') == 1, 'not exactly one line'
        v = json.loads(text, object_pairs_hook=pairs, parse_constant=constant)
        assert type(v) is dict, 'not an object'
        assert v.get('schema_version') == '1.0', 'schema_version'
        assert type(v.get('command')) is str, 'command'
        assert v.get('status') in ('pass', 'fail', 'error'), 'status'
        assert type(v.get('exit_code')) is int and v['exit_code'] == int(code), 'exit_code %r is not %s' % (v.get('exit_code'), code)
        assert (v['status'] == 'pass') == (v['exit_code'] == 0), 'status and exit_code disagree'
        if v['status'] == 'error':
            e = v['error']
            assert e['code'] in ('USAGE', 'CONFIG', 'MISSING_DEPENDENCY', 'IO') and type(e['message']) is str, 'error'
            assert v['exit_code'] == (3 if e['code'] == 'MISSING_DEPENDENCY' else 2), 'error exit code'
        print('ok')
    except Exception as err:
        print(str(err).replace('\n', ' ') or type(err).__name__)
"#,
        &[],
        wire.as_bytes(),
    );
    assert_eq!(answer.lines().count(), samples.len());
    let bad: Vec<_> = samples
        .iter()
        .zip(answer.lines())
        .filter(|(_, verdict)| *verdict != "ok")
        .map(|((context, code, out), verdict)| {
            format!(
                "{context}: {verdict}; exit {code}, stdout {:?}",
                String::from_utf8_lossy(out)
            )
        })
        .collect();
    assert!(
        bad.is_empty(),
        "{} bad --json outputs:\n{}",
        bad.len(),
        bad[..bad.len().min(8)].join("\n")
    );
}

const COMMANDS: &[&str] = &[
    "doctor",
    "verify",
    "ui",
    "audit",
    "grade",
    "receipt",
    "packet",
    "init",
    "completions",
    "help",
    "nope",
    "",
];
const FLAGS: &[&str] = &[
    "--json",
    "--no-color",
    "--help",
    "-h",
    "--version",
    "-V",
    "--cgroup",
    "--lean-root",
    "--memory-mib",
    "--timeout-ms",
    "--demo",
    "--snapshot",
    "--host",
    "--port",
    "--agent",
    "--dir",
    "--dry-run",
    "--tools-dir",
    "--bogus",
    "-x",
    "--json=1",
    "--dry-run=no",
    "--port=0",
    "--port=",
    "--agent=all",
    "--memory-mib=64",
    "--",
    "-",
];
const VALUES: &[&str] = &[
    "0",
    "1",
    "63",
    "64",
    "65536",
    "65537",
    "600000",
    "600001",
    "-1",
    "18446744073709551616",
    "1e3",
    " 8",
    "",
    "all",
    "claude",
    "codex",
    "cursor",
    "opencode",
    "vim",
    "bash",
    "zsh",
    "fish",
    "127.0.0.1",
    "localhost",
    "65535",
    "8765",
    ".",
    "x",
    "missing/file",
    "é ü",
    "--",
    "=",
    "exit=2",
];
/// Flags after which the next word is a value.
const VALUED: &[&str] = &[
    "--cgroup",
    "--lean-root",
    "--memory-mib",
    "--timeout-ms",
    "--snapshot",
    "--host",
    "--port",
    "--agent",
    "--dir",
    "--tools-dir",
];

#[test]
fn random_argv_exits_cleanly() {
    let world = World::new("argv");
    let count = cases(1500);
    let mut samples = Vec::new();
    let mut codes: BTreeMap<i32, usize> = BTreeMap::new();
    for case in 0..count {
        let rng = &mut Rng::new(SEED, case as u64);
        let command = *rng.pick(COMMANDS);
        let bridged = BRIDGE.iter().any(|(name, _)| *name == command);
        let mut argv: Vec<String> = Vec::new();
        let mut leading = false;
        if rng.chance(8) && !bridged {
            argv.push(
                rng.pick(&["--no-color", "--json", "--help", "--version", "--bogus"])
                    .to_string(),
            );
            leading = true;
        }
        if !command.is_empty() {
            argv.push(command.to_string());
        }
        if bridged {
            argv.extend(["--tools-dir".to_string(), world.tools.display().to_string()]);
        }
        for _ in 0..rng.below(5) {
            match rng.below(5) {
                0 => argv.push(rng.pick(VALUES).to_string()),
                1 => argv.push("--json".to_string()),
                _ => {
                    argv.push(rng.pick(FLAGS).to_string());
                    if rng.chance(55) {
                        argv.push(rng.pick(VALUES).to_string());
                    }
                }
            }
        }
        let mut process = world.command();
        process.args(&argv);
        let stdin = if rng.chance(50) {
            b"module\ntheorem t : True := trivial\n".to_vec()
        } else {
            rng.bytes(200)
        };
        let serves = command == "ui";
        let ran = run(
            process,
            &stdin,
            Duration::from_millis(if serves { 700 } else { 20_000 }),
        );
        let context = format!("seed {SEED:#x} case {case}: {argv:?}");
        let err = String::from_utf8_lossy(&ran.stderr).into_owned();
        assert!(!err.contains("panicked"), "{context}: {err}");
        if ran.killed {
            assert!(serves, "{context}: hangs");
            continue;
        }
        assert_eq!(ran.signal, None, "{context}: {err}");
        let code = ran.code.unwrap();
        assert!((0..=3).contains(&code), "{context}: exit {code} {err}");
        *codes.entry(code).or_default() += 1;
        let informational = argv
            .iter()
            .any(|a| ["--help", "-h", "--version", "-V", "help"].contains(&a.as_str()));
        if command == "verify" && !informational && !leading {
            assert!(
                code >= 2,
                "{context}: verify without an environment exits {code}"
            );
        }
        // Where --json could be another flag's value, or follows "--", the output form is open.
        let plain_json = argv.iter().enumerate().any(|(i, a)| {
            a == "--json"
                && !argv[..i].iter().any(|p| p == "--")
                && !(i > 0 && VALUED.contains(&argv[i - 1].as_str()))
        });
        if plain_json && !informational && !(command == "completions" && code == 0) {
            samples.push((context, code, ran.stdout));
        }
    }
    check_json(&samples);
    world.assert_no_lean_ran();
    // Exit 3 depends on what the machine lacks, so only these two are certain.
    for code in [0, 2] {
        assert!(
            codes.contains_key(&code),
            "exit {code} never happened: {codes:?}"
        );
    }
    println!(
        "cli argv: {count} cases, {} JSON objects checked, exit codes {codes:?}",
        samples.len()
    );
}

#[test]
fn doctor_and_verify_never_run_lean_and_never_pass_without_an_environment() {
    let world = World::new("lean");
    let count = cases(500);
    let lean_root = world.root().join("lean").display().to_string();
    let cgroup = world.root().join("a").display().to_string();
    let module = world.cwd.join("ok.lean");
    std::fs::write(&module, "module\ntheorem t : True := trivial\n").unwrap();
    let mut samples = Vec::new();
    for case in 0..count {
        let rng = &mut Rng::new(SEED ^ 2, case as u64);
        let mut command = world.command();
        let mut argv = vec!["verify".to_string()];
        let mut stdin = b"module\n".to_vec();
        match rng.below(6) {
            0 => argv.push(module.display().to_string()),
            1 => argv.push("-".into()),
            2 => argv.push("absent.lean".into()),
            3 => stdin = rng.bytes(300),
            4 => stdin = vec![b'a'; 1024 * 1024 + rng.below(3)],
            _ => {}
        }
        if rng.chance(70) {
            let dir = *rng.pick(&[
                cgroup.as_str(),
                "/sys/fs/cgroup/absent",
                "relative",
                "/",
                "/sys/fs/cgroup",
            ]);
            if rng.chance(50) {
                argv.extend(["--cgroup".into(), dir.into()]);
            } else {
                command.env("CONJECTION_CGROUP", dir);
            }
        }
        if rng.chance(70) {
            let dir = *rng.pick(&[lean_root.as_str(), "/absent", "relative", "/usr"]);
            if rng.chance(50) {
                argv.push(format!("--lean-root={dir}"));
            } else {
                command.env("CONJECTION_LEAN_ROOT", dir);
            }
        }
        argv.push("--json".into());
        command.args(&argv);
        if case % 10 == 0 {
            let mut doctor = world.command();
            doctor.args(["doctor", "--json"]);
            let ran = run(doctor, b"", Duration::from_secs(20));
            let code = ran.code.unwrap();
            assert!(code == 0 || code == 3, "doctor exit {code}");
            samples.push((format!("doctor {case}"), code, ran.stdout));
        }
        let ran = run(command, &stdin, Duration::from_secs(20));
        let context = format!("seed {:#x} case {case}: {argv:?}", SEED ^ 2);
        let code = ran
            .code
            .unwrap_or_else(|| panic!("{context}: signal {:?}", ran.signal));
        assert!(code == 2 || code == 3, "{context}: exit {code}");
        samples.push((context, code, ran.stdout));
    }
    check_json(&samples);
    world.assert_no_lean_ran();
    println!(
        "cli verify: {count} cases, {} doctor runs, no Lean tool executed",
        count.div_ceil(10)
    );
}

/// Relative path to contents (or link target) of everything under dir.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().display().to_string();
            let meta = path.symlink_metadata().unwrap();
            if meta.is_symlink() {
                into.insert(
                    name,
                    std::fs::read_link(&path)
                        .unwrap()
                        .display()
                        .to_string()
                        .into_bytes(),
                );
            } else if meta.is_dir() {
                into.insert(name + "/", Vec::new());
                walk(root, &path, into);
            } else {
                into.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut all = BTreeMap::new();
    walk(dir, dir, &mut all);
    all
}

const SKILL: &str = ".claude/skills/conjection/SKILL.md";
const RULE: &str = ".cursor/rules/conjection.mdc";

fn surrounding(rng: &mut Rng) -> String {
    const PIECES: &[&str] = &[
        "# Rules",
        "\n",
        "\n\n",
        "\r\n",
        "  ",
        "\t",
        "é 漢 𝔘",
        "- keep this",
        "<!-- other:begin -->",
        "<!-- conjection -->",
        "conjection:begin",
        "`code`",
        "\u{feff}",
        "trailing   ",
        "\r",
        "x",
    ];
    (0..rng.below(12)).map(|_| *rng.pick(PIECES)).collect()
}

#[test]
fn init_keeps_foreign_bytes_and_refuses_unsafe_targets() {
    let world = World::new("init");
    let count = cases(600);
    let mut samples = Vec::new();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for case in 0..count {
        let rng = &mut Rng::new(SEED ^ 3, case as u64);
        let base = world.cwd.join(case.to_string());
        let dir = base.join("project");
        let outside = base.join("outside");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "keep").unwrap();
        let agent = *rng.pick(&["all", "all", "claude", "codex", "opencode", "cursor"]);
        let wants = |a: &str| agent == "all" || agent == a;
        let block = wants("codex") || wants("opencode");
        let context = format!("seed {:#x} case {case} agent {agent}", SEED ^ 3);

        let (before, after) = (surrounding(rng), surrounding(rng));
        let mut existing: Option<String> = None;
        let mut refused = false;
        let kind = match rng.below(10) {
            0 => "empty",
            1 | 2 => {
                existing = Some(before.clone() + &after);
                "no block"
            }
            3 | 4 => {
                existing = Some(format!(
                    "{before}\n{BEGIN}\nstale {}\n{END}\n{after}",
                    rng.next()
                ));
                "block"
            }
            5 => {
                existing = Some(match rng.below(5) {
                    0 => format!("{before}\n{BEGIN}\n{after}"),
                    1 => format!("{before}\n{END}\n{after}"),
                    2 => format!("{before}\n{END}\nx\n{BEGIN}\n{after}"),
                    3 => format!("{BEGIN}\n{END}\n{before}\n{BEGIN}\n{END}\n"),
                    _ => format!("{BEGIN}\n{BEGIN}\n{END}\n"),
                });
                refused = block;
                "bad markers"
            }
            6 => {
                let (rel, mine) = if rng.chance(50) {
                    (SKILL, wants("claude"))
                } else {
                    (RULE, wants("cursor"))
                };
                std::fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
                std::fs::write(dir.join(rel), "my own file\n").unwrap();
                refused = mine;
                "foreign skill"
            }
            7 | 8 => {
                let (link, mine) = *rng.pick(&[
                    (".claude", wants("claude")),
                    (".claude/skills", wants("claude")),
                    (".claude/skills/conjection", wants("claude")),
                    (SKILL, wants("claude")),
                    (".cursor", wants("cursor")),
                    (".cursor/rules", wants("cursor")),
                    (RULE, wants("cursor")),
                    ("AGENTS.md", block),
                ]);
                let path = dir.join(link);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                let file = link.ends_with(".md") || link.ends_with(".mdc");
                symlink(
                    if file {
                        outside.join("keep")
                    } else {
                        outside.clone()
                    },
                    path,
                )
                .unwrap();
                refused = mine;
                "escape"
            }
            _ => {
                existing = Some(format!("{before}\n{BEGIN}\n{END}"));
                "empty block"
            }
        };
        *seen.entry(kind).or_default() += 1;
        if let Some(text) = &existing {
            std::fs::write(dir.join("AGENTS.md"), text).unwrap();
        }
        let start = snapshot(&base);
        let init = |dry: bool| {
            let mut command = world.command();
            command
                .args(["init", "--json", "--agent", agent, "--dir"])
                .arg(&dir);
            if dry {
                command.arg("--dry-run");
            }
            run(command, b"", Duration::from_secs(20))
        };
        let dry = init(true);
        assert_eq!(snapshot(&base), start, "{context} {kind}: --dry-run wrote");
        let first = init(false);
        let code = first.code.unwrap();
        samples.push((format!("{context} {kind}"), code, first.stdout.clone()));
        samples.push((
            format!("{context} {kind} dry"),
            dry.code.unwrap(),
            dry.stdout,
        ));
        if refused {
            assert_eq!(
                (code, dry.code),
                (2, Some(2)),
                "{context} {kind}: must be refused; AGENTS.md {existing:?}"
            );
            assert_eq!(
                snapshot(&base),
                start,
                "{context} {kind}: refused but wrote"
            );
            continue;
        }
        assert_eq!(
            (code, dry.code),
            (0, Some(0)),
            "{context} {kind}: {existing:?} {}",
            String::from_utf8_lossy(&first.stdout)
        );
        let now = snapshot(&base);
        // Exactly the wanted files changed, and no temporary file is left.
        let mut files: Vec<&str> = Vec::new();
        if wants("claude") {
            files.push(SKILL);
        }
        if block {
            files.push("AGENTS.md");
        }
        if wants("cursor") {
            files.push(RULE);
        }
        let touched: Vec<_> = now
            .iter()
            .filter(|(name, body)| !name.ends_with('/') && start.get(*name) != Some(*body))
            .map(|(name, _)| name.clone())
            .collect();
        let mut expected: Vec<_> = files.iter().map(|f| format!("project/{f}")).collect();
        expected.sort();
        assert_eq!(touched, expected, "{context} {kind}");
        assert!(
            start.keys().all(|k| now.contains_key(k)),
            "{context}: a file vanished"
        );
        for file in &files {
            let text = String::from_utf8(now[&format!("project/{file}")].clone()).unwrap();
            assert!(
                text.contains("conjection:begin"),
                "{context}: {file} has no marker"
            );
        }
        if block {
            let text = std::str::from_utf8(&now["project/AGENTS.md"]).unwrap();
            assert_eq!(
                (text.matches(BEGIN).count(), text.matches(END).count()),
                (1, 1),
                "{context}"
            );
            if let Some(old) = &existing {
                match old.split_once(BEGIN) {
                    Some((head, rest)) => {
                        let tail = rest.split_once(END).unwrap().1;
                        assert!(
                            text.starts_with(&format!("{head}{BEGIN}")),
                            "{context}: bytes before the block changed\n{old:?}\n{text:?}"
                        );
                        assert!(
                            text.ends_with(&format!("{END}{tail}")),
                            "{context}: bytes after the block changed\n{old:?}\n{text:?}"
                        );
                    }
                    None => assert!(
                        text.starts_with(old.as_str()),
                        "{context}: old content changed\n{old:?}\n{text:?}"
                    ),
                }
            }
        }
        let second = init(false);
        assert_eq!(second.code, Some(0), "{context}: second run");
        assert_eq!(snapshot(&base), now, "{context}: second run changed files");
        let report = String::from_utf8(second.stdout).unwrap().replace(' ', "");
        assert_eq!(
            report.matches(r#""action":"unchanged""#).count(),
            files.len(),
            "{context}: {report}"
        );
    }
    check_json(&samples);
    assert_eq!(seen.len(), 7, "{seen:?}");
    println!("cli init: {count} cases {seen:?}");
}

#[test]
fn bridge_passes_arguments_and_exit_codes_through() {
    let world = World::new("bridge");
    let count = cases(500);
    let mut samples = Vec::new();
    for case in 0..count {
        let rng = &mut Rng::new(SEED ^ 4, case as u64);
        let (name, script) = *rng.pick(&BRIDGE);
        let json = rng.chance(50);
        let mut passed: Vec<String> = (0..rng.below(5))
            .map(|_| {
                rng.pick(&[
                    "--help",
                    "-h",
                    "--version",
                    "--bogus",
                    "-x",
                    "a b",
                    "é",
                    "",
                    "--out=/x",
                    "--dry-run",
                    "--port",
                    "'q'",
                    "$(id)",
                    "*",
                    "--no-color",
                    "help",
                    "-",
                ])
                .to_string()
            })
            .collect();
        let want = match rng.below(8) {
            0 => {
                passed.push("die".into());
                1
            }
            1..=5 => {
                let status = *rng.pick(&[0, 1, 2, 3, 4, 77, 255]);
                passed.push(format!("exit={status}"));
                if status <= 2 {
                    status
                } else {
                    1
                }
            }
            _ => 0,
        };
        let mut argv = vec![name.to_string()];
        if rng.chance(50) {
            argv.extend(["--tools-dir".to_string(), world.tools.display().to_string()]);
        } else {
            argv.push(format!("--tools-dir={}", world.tools.display()));
        }
        let at = rng.below(passed.len() + 1);
        argv.extend(passed[..at].iter().cloned());
        if json {
            argv.push("--json".into());
        }
        argv.extend(passed[at..].iter().cloned());
        let context = format!("seed {:#x} case {case}: {argv:?}", SEED ^ 4);
        let mut command = world.command();
        command
            .args(&argv)
            .env("XDG_CACHE_HOME", world.root().join("cache"));
        let ran = run(command, b"", Duration::from_secs(20));
        assert_eq!(
            ran.code,
            Some(want),
            "{context}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let text = String::from_utf8_lossy(&ran.stdout).into_owned();
        let argv_line = format!(
            "ARGV {}",
            passed
                .iter()
                .map(|a| hex(a.as_bytes()))
                .collect::<Vec<_>>()
                .join("\x1f")
        );
        if json {
            samples.push((context.clone(), want, ran.stdout.clone()));
            // In JSON the unit separator is escaped.
            let escaped = argv_line.replace('\x1f', "\\u001f");
            assert!(text.contains(&escaped), "{context}: {text}");
            assert!(
                text.contains(script) && text.contains("to stderr"),
                "{context}: {text}"
            );
        } else {
            assert_eq!(text.lines().next(), Some(argv_line.as_str()), "{context}");
            assert!(text.contains(&format!("NAME {script}\n")), "{context}");
            let pyc = world.root().join("cache/conjection/pycache");
            assert!(
                text.contains(&format!("PYC {}\n", pyc.display())),
                "{context}: {text}"
            );
            assert_eq!(ran.stderr, b"to stderr\n", "{context}");
        }
    }
    check_json(&samples);
    println!("cli bridge: {count} cases");
}

#[test]
fn wrong_tools_location_and_bad_config_are_errors() {
    let world = World::new("config");
    let mut samples = Vec::new();
    let empty = world.root().join("a").display().to_string();
    for (name, _) in BRIDGE {
        for dir in [empty.as_str(), "/absent"] {
            let mut command = world.command();
            command.args([name, "--tools-dir", dir, "--json"]);
            let ran = run(command, b"", Duration::from_secs(20));
            assert_eq!(ran.code, Some(3), "{name} --tools-dir {dir}");
            samples.push((format!("{name} {dir}"), 3, ran.stdout));
        }
    }
    let config = world.root().join("home/.config/conjection");
    std::fs::create_dir_all(&config).unwrap();
    let count = cases(500);
    let tools = world.tools.display().to_string();
    for case in 0..count {
        let rng = &mut Rng::new(SEED ^ 5, case as u64);
        let good = format!(r#"{{"tools_dir":"{tools}"}}"#);
        let text = match rng.below(9) {
            0 => r#"{"colour":"x"}"#.to_string(),
            1 => r#"{"tools_dir":"relative"}"#.to_string(),
            2 => r#"{"tools_dir":1}"#.to_string(),
            3 => r#"[]"#.to_string(),
            4 => good[..rng.below(good.len())].to_string(),
            5 => format!(r#"{{"tools_dir":"{tools}","tools_dir":"{tools}"}}"#),
            6 => format!("{good}{}", rng.pick(&["x", "{}", ",", "\0"])),
            7 => "\u{feff}".to_string() + &good,
            _ => format!("!{}", String::from_utf8_lossy(&rng.bytes(60))),
        };
        std::fs::write(config.join("config.json"), &text).unwrap();
        let mut command = world.command();
        command
            .env_remove("CONJECTION_HOME")
            .args(["grade", "--json"]);
        let ran = run(command, b"", Duration::from_secs(20));
        assert_eq!(
            ran.code,
            Some(2),
            "seed {:#x} case {case}: config {text:?}",
            SEED ^ 5
        );
        assert!(
            String::from_utf8_lossy(&ran.stdout).contains("\"CONFIG\""),
            "config {text:?}"
        );
        samples.push((format!("config {text:?}"), 2, ran.stdout));
    }
    // The same key, well formed, is used.
    std::fs::write(
        config.join("config.json"),
        format!(r#"{{"tools_dir":"{tools}"}}"#),
    )
    .unwrap();
    let mut command = world.command();
    command
        .env_remove("CONJECTION_HOME")
        .args(["grade", "exit=2"]);
    assert_eq!(run(command, b"", Duration::from_secs(20)).code, Some(2));
    check_json(&samples);
    println!("cli config: {count} bad configs");
}

#[test]
fn tools_from_before_the_withdrawal_are_refused() {
    let world = World::new("old-tools");
    for script in ["grader.py", "receipt_pack.py"] {
        std::fs::write(world.tools.join(script), "print('x PASS')\n").unwrap();
    }
    for name in ["grade", "receipt"] {
        for json in [false, true] {
            let mut command = world.command();
            command.arg(name).arg("--tools-dir").arg(&world.tools);
            if json {
                command.arg("--json");
            }
            let ran = run(command, b"", Duration::from_secs(20));
            assert_eq!(ran.code, Some(3), "{name}");
            assert!(!String::from_utf8_lossy(&ran.stdout).contains("PASS"));
        }
    }
}

#[test]
fn a_closed_stdout_is_quiet() {
    let world = World::new("pipe");
    let tools = world.tools.display().to_string();
    let commands: &[&[&str]] = &[
        &["--help"],
        &["--version"],
        &["help", "verify"],
        &["doctor"],
        &["doctor", "--json"],
        &["completions", "bash"],
        &["completions", "zsh"],
        &["completions", "fish"],
        &["init", "--dry-run"],
        &["init", "--dry-run", "--json"],
        &["verify", "--json"],
        &["audit"],
        &["audit", "--json"],
        &["ui", "--demo", "--port", "0"],
        &["grade", "--tools-dir", &tools, "--json"],
        &["bogus", "--json"],
    ];
    for argv in commands {
        // The write end of a pipe whose reader has already exited.
        let mut gone = Command::new("true").stdin(Stdio::piped()).spawn().unwrap();
        let pipe = gone.stdin.take().unwrap();
        gone.wait().unwrap();
        let mut command = world.command();
        command
            .args(*argv)
            .stdin(Stdio::null())
            .stdout(Stdio::from(pipe))
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let limit = Duration::from_secs(if argv[0] == "ui" { 1 } else { 10 });
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() && started.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(5));
        }
        // ui keeps serving after the failed banner, or ends; both are quiet.
        let _ = child.kill();
        let out = child.wait_with_output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !err.contains("panicked") && !err.contains("Broken pipe"),
            "{argv:?}: {err}"
        );
        match out.status.code() {
            Some(code) => assert!((0..=3).contains(&code), "{argv:?}: exit {code}: {err}"),
            None => assert!(
                argv[0] == "ui" && out.status.signal() == Some(9),
                "{argv:?}: {:?}",
                out.status
            ),
        }
    }
}

#[test]
fn completions_are_valid_shell_and_name_every_command() {
    let world = World::new("completions");
    for shell in ["bash", "zsh", "fish"] {
        let mut command = world.command();
        command.args(["completions", shell]);
        let ran = run(command, b"", Duration::from_secs(20));
        assert_eq!(ran.code, Some(0), "{shell}");
        let text = String::from_utf8(ran.stdout).unwrap();
        for word in [
            "doctor",
            "verify",
            "ui",
            "audit",
            "grade",
            "receipt",
            "packet",
            "init",
            "completions",
            "help",
        ] {
            assert!(text.contains(word), "{shell} lacks {word}");
        }
        for flag in [
            "json",
            "cgroup",
            "lean-root",
            "memory-mib",
            "timeout-ms",
            "demo",
            "snapshot",
            "port",
            "tools-dir",
            "agent",
            "dry-run",
            "no-color",
        ] {
            assert!(text.contains(flag), "{shell} lacks {flag}");
        }
        if shell == "bash" {
            let check = common::run(Command::new("bash").arg("-n"), text.as_bytes());
            assert!(
                check.status.success(),
                "bash -n: {}",
                String::from_utf8_lossy(&check.stderr)
            );
        }
    }
}
