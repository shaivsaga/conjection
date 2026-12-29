//! Argument parsing, the glue of each command and all output.
//! Exit codes: 0 pass, 1 check failed, 2 usage or configuration error, 3 missing dependency.

use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, IsTerminal, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use lean_sandbox_verifier as verifier;

use crate::json::{self, Value};
use crate::{audit, bridge, completions, doctor, init, sha256, ui};

pub struct Command {
    pub name: &'static str,
    pub summary: &'static str,
    pub usage: &'static str,
    /// Flags without a value. `--help` is accepted everywhere and not listed.
    pub switches: &'static [&'static str],
    /// Flags that take a value.
    pub values: &'static [&'static str],
}

pub const GLOBAL_FLAGS: [&str; 3] = ["--no-color", "--help", "--version"];

const BRIDGE_SWITCHES: &[&str] = &["--json"];
const BRIDGE_VALUES: &[&str] = &["--tools-dir"];

pub const COMMANDS: [Command; 10] = [
    Command {
        name: "doctor",
        summary: "check what this machine has",
        usage: "doctor [--json]",
        switches: &["--json"],
        values: &[],
    },
    Command {
        name: "verify",
        summary: "run one Lean module in a sandbox",
        usage: "verify [FILE|-] [--cgroup DIR] [--lean-root DIR] [--memory-mib N] [--timeout-ms N] [--json]\n\
                The source is FILE or standard input. A clean exit is not a proof.",
        switches: &["--json"],
        values: &["--cgroup", "--lean-root", "--memory-mib", "--timeout-ms"],
    },
    Command {
        name: "ui",
        summary: "serve the read-only cockpit",
        usage: "ui [--demo | --snapshot FILE] [--host 127.0.0.1] [--port 8765] [--json]\n\
                Loopback only. Port 0 picks a free port.",
        switches: &["--demo", "--json"],
        values: &["--snapshot", "--host", "--port"],
    },
    Command {
        name: "audit",
        summary: "check repository rules",
        usage: "audit [PATH] [--json]",
        switches: &["--json"],
        values: &[],
    },
    Command {
        name: "grade",
        summary: "run diagnostic checks on a proof bundle",
        usage: "grade [--tools-dir DIR] [--json] ARGS...\n\
                Never accepts a proof: it always reports FAIL. Use `lake comparator`.\n\
                Other arguments go to grader.py, --help included.",
        switches: BRIDGE_SWITCHES,
        values: BRIDGE_VALUES,
    },
    Command {
        name: "receipt",
        summary: "withdrawn in v0.4.1; always fails",
        usage: "receipt [--tools-dir DIR] [--json] ARGS...\n\
                Other arguments go to receipt_pack.py, --help included.",
        switches: BRIDGE_SWITCHES,
        values: BRIDGE_VALUES,
    },
    Command {
        name: "packet",
        summary: "build a problem packet",
        usage: "packet [--tools-dir DIR] [--json] ARGS...\n\
                Other arguments go to packet.py, --help included.",
        switches: BRIDGE_SWITCHES,
        values: BRIDGE_VALUES,
    },
    Command {
        name: "init",
        summary: "add agent instructions to a project",
        usage: "init [--agent claude|codex|opencode|cursor|all] [--dir .] [--dry-run] [--json]",
        switches: &["--dry-run", "--json"],
        values: &["--agent", "--dir"],
    },
    Command {
        name: "completions",
        summary: "print a shell completion script",
        usage: "completions bash|zsh|fish",
        switches: &[],
        values: &[],
    },
    Command {
        name: "help",
        summary: "show help",
        usage: "help [COMMAND]",
        switches: &[],
        values: &[],
    },
];

/// Why a command could not give a verdict.
#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Failure {
        Failure {
            code,
            message: message.into(),
        }
    }

    pub fn usage(message: impl Into<String>) -> Failure {
        Failure::new("USAGE", message)
    }

    pub fn config(message: impl Into<String>) -> Failure {
        Failure::new("CONFIG", message)
    }

    pub fn missing(message: impl Into<String>) -> Failure {
        Failure::new("MISSING_DEPENDENCY", message)
    }

    pub fn io(message: impl Into<String>) -> Failure {
        Failure::new("IO", message)
    }

    pub fn exit_code(&self) -> u8 {
        if self.code == "MISSING_DEPENDENCY" {
            3
        } else {
            2
        }
    }
}

// Output errors such as a closed pipe end quietly.
fn out(text: &str) {
    let mut stdout = io::stdout().lock();
    let _ = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush());
}

fn complain(message: &str) {
    let _ = writeln!(io::stderr().lock(), "conjection: {message}");
}

fn object(command: &str, status: &str, exit: u8, fields: Vec<(&str, Value)>) -> String {
    let mut members = vec![
        ("schema_version".to_string(), Value::from("1.0")),
        ("command".to_string(), command.into()),
        ("status".to_string(), status.into()),
        ("exit_code".to_string(), u64::from(exit).into()),
    ];
    members.extend(fields.into_iter().map(|(k, v)| (k.to_string(), v)));
    format!("{}\n", Value::Obj(members))
}

fn error_field(code: &str, message: &str) -> (&'static str, Value) {
    let error = Value::obj([("code", code.into()), ("message", message.into())]);
    ("error", error)
}

fn fail(command: &str, json: bool, failure: &Failure) -> u8 {
    let exit = failure.exit_code();
    if json {
        let fields = vec![error_field(failure.code, &failure.message)];
        out(&object(command, "error", exit, fields));
    } else {
        complain(&failure.message);
    }
    exit
}

/// What a finished command has to say.
struct Report {
    exit: u8,
    status: &'static str,
    fields: Vec<(&'static str, Value)>,
    text: String,
}

impl Report {
    fn verdict(passed: bool, fields: Vec<(&'static str, Value)>, text: String) -> Report {
        Report {
            exit: u8::from(!passed),
            status: if passed { "pass" } else { "fail" },
            fields,
            text,
        }
    }
}

#[derive(Default)]
struct Args {
    switches: Vec<&'static str>,
    values: BTreeMap<&'static str, OsString>,
    positional: Vec<OsString>,
}

impl Args {
    fn has(&self, flag: &str) -> bool {
        self.switches.contains(&flag)
    }

    fn value(&self, flag: &str) -> Option<&OsStr> {
        self.values.get(flag).map(OsString::as_os_str)
    }
}

// `--flag=value` as its two parts.
fn split_flag(token: &OsStr) -> (&OsStr, Option<&OsStr>) {
    let bytes = token.as_bytes();
    match bytes.iter().position(|&b| b == b'=') {
        Some(at) if bytes.starts_with(b"--") => (
            OsStr::from_bytes(bytes.get(..at).unwrap_or_default()),
            Some(OsStr::from_bytes(bytes.get(at + 1..).unwrap_or_default())),
        ),
        _ => (token, None),
    }
}

// The value of `flag`: written after `=`, or else the next token.
fn take_value<'a>(
    flag: &str,
    inline: Option<&OsStr>,
    rest: &mut impl Iterator<Item = &'a OsString>,
) -> Result<OsString, Failure> {
    inline
        .map(OsStr::to_os_string)
        .or_else(|| {
            rest.next()
                .filter(|v| !v.as_bytes().starts_with(b"--"))
                .cloned()
        })
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Failure::usage(format!("{flag} needs a value")))
}

fn parse(command: &Command, tokens: &[OsString], positional: usize) -> Result<Args, Failure> {
    let mut args = Args::default();
    let mut rest = tokens.iter();
    let mut flags_done = false;
    while let Some(token) = rest.next() {
        let bytes = token.as_bytes();
        if !flags_done && bytes == b"--" {
            flags_done = true;
            continue;
        }
        if flags_done || !bytes.starts_with(b"-") || bytes == b"-" {
            if args.positional.len() >= positional {
                let shown = token.to_string_lossy();
                return Err(Failure::usage(format!("unexpected argument {shown}")));
            }
            args.positional.push(token.clone());
            continue;
        }
        let (name, inline) = split_flag(token);
        let name = if name == "-h" {
            OsStr::new("--help")
        } else {
            name
        };
        let known = |list: &[&'static str]| list.iter().copied().find(|&f| name == f);
        if let Some(flag) = known(command.switches).or_else(|| known(&["--help"])) {
            if inline.is_some() {
                return Err(Failure::usage(format!("{flag} takes no value")));
            }
            if args.has(flag) {
                return Err(Failure::usage(format!("{flag} given twice")));
            }
            args.switches.push(flag);
        } else if let Some(flag) = known(command.values) {
            let value = take_value(flag, inline, &mut rest)?;
            if args.values.insert(flag, value).is_some() {
                return Err(Failure::usage(format!("{flag} given twice")));
            }
        } else {
            let shown = name.to_string_lossy();
            return Err(Failure::usage(format!("unknown flag {shown}")));
        }
    }
    Ok(args)
}

// XDG: unset, empty or relative variables fall back to the default under the home directory.
fn base_dir(variable: Option<OsString>, fallback: &str) -> PathBuf {
    let absolute = |v: OsString| Some(PathBuf::from(v)).filter(|p| p.is_absolute());
    variable.and_then(absolute).unwrap_or_else(|| {
        let home = env::var_os("HOME").and_then(absolute);
        // Never a relative path: that would read settings from the current directory.
        home.unwrap_or_else(|| PathBuf::from("/nonexistent"))
            .join(fallback)
    })
}

pub fn config_dir() -> PathBuf {
    base_dir(env::var_os("XDG_CONFIG_HOME"), ".config").join("conjection")
}

pub fn state_dir() -> PathBuf {
    base_dir(env::var_os("XDG_STATE_HOME"), ".local/state").join("conjection")
}

pub fn cache_dir() -> PathBuf {
    base_dir(env::var_os("XDG_CACHE_HOME"), ".cache").join("conjection")
}

#[derive(Default)]
pub struct Config {
    pub cgroup: Option<PathBuf>,
    pub lean_root: Option<PathBuf>,
    pub tools_dir: Option<PathBuf>,
}

/// The optional config file.
pub fn load_config() -> Result<Config, Failure> {
    let path = config_dir().join("config.json");
    let bad = |what: &str| Failure::config(format!("config.json: {what}"));
    let mut config = Config::default();
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 65_536 => {}
        Ok(_) => return Err(bad("not a small regular file")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(config),
        Err(err) => return Err(bad(&err.to_string())),
    }
    let raw = fs::read(&path).map_err(|err| bad(&err.to_string()))?;
    let value = json::parse(&raw).map_err(|err| bad(&err))?;
    let Value::Obj(members) = value else {
        return Err(bad("expected an object"));
    };
    for (key, value) in members {
        let slot = match key.as_str() {
            "cgroup" => &mut config.cgroup,
            "lean_root" => &mut config.lean_root,
            "tools_dir" => &mut config.tools_dir,
            _ => return Err(bad(&format!("unknown key {key}"))),
        };
        let path = value.as_str().map(PathBuf::from);
        *slot = Some(
            path.filter(|p| p.is_absolute())
                .ok_or_else(|| bad(&format!("{key} must be an absolute path")))?,
        );
    }
    Ok(config)
}

fn doctor_report(color: bool) -> Report {
    let checks = doctor::run();
    let passed = !checks.iter().any(|c| c.required && c.status == "missing");
    let mut text = String::new();
    let mut list = Vec::new();
    for check in checks {
        let paint = match check.status {
            "ok" => "32",
            "warn" => "33",
            _ => "31",
        };
        let status = format!("{:<7}", check.status);
        let status = if color {
            format!("\x1b[{paint}m{status}\x1b[0m")
        } else {
            status
        };
        text += &format!("{status} {:<9} {}\n", check.name, check.detail);
        if let Some(hint) = check.hint {
            text += &format!("        hint: {hint}\n");
        }
        list.push(Value::obj([
            ("name", check.name.into()),
            ("status", check.status.into()),
            ("required", check.required.into()),
            ("detail", check.detail.into()),
            ("hint", check.hint.map_or(Value::Null, Value::from)),
        ]));
    }
    let shown = |p: PathBuf| Value::from(p.to_string_lossy().into_owned());
    let paths = Value::obj([
        ("config", shown(config_dir())),
        ("state", shown(state_dir())),
        ("cache", shown(cache_dir())),
    ]);
    let fields = vec![
        ("version", env!("CARGO_PKG_VERSION").into()),
        ("checks", Value::Arr(list)),
        ("paths", paths),
    ];
    let mut report = Report::verdict(passed, fields, text);
    if !passed {
        report.exit = 3;
    }
    report
}

fn verify(args: &Args) -> Result<Report, Failure> {
    let flag_path = |flag: &str| args.value(flag).map(PathBuf::from);
    let env_path = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut cgroup = flag_path("--cgroup").or_else(|| env_path(env::var_os("CONJECTION_CGROUP")));
    let mut root =
        flag_path("--lean-root").or_else(|| env_path(env::var_os("CONJECTION_LEAN_ROOT")));
    if cgroup.is_none() || root.is_none() {
        let config = load_config()?;
        cgroup = cgroup.or(config.cgroup);
        root = root.or(config.lean_root);
    }
    let cgroup = cgroup.ok_or_else(|| Failure::usage("no cgroup parent: pass --cgroup DIR"))?;
    let root = root.ok_or_else(|| Failure::usage("no Lean toolchain: pass --lean-root DIR"))?;
    if !cgroup.is_absolute() || !root.is_absolute() {
        return Err(Failure::usage(
            "--cgroup and --lean-root must be absolute paths",
        ));
    }
    let mut list = vec![
        cgroup.clone().into_os_string(),
        root.clone().into_os_string(),
    ];
    for flag in ["--memory-mib", "--timeout-ms"] {
        if let Some(value) = args.value(flag) {
            list.extend([flag.into(), value.to_os_string()]);
        }
    }
    let options = verifier::parse(&list)
        .map_err(|_| Failure::usage("--memory-mib must be 64..65536 and --timeout-ms 1..600000"))?;

    let input = match args.positional.first().filter(|f| *f != "-") {
        Some(file) => File::open(file).and_then(verifier::read_module),
        None => verifier::read_module(io::stdin().lock()),
    };
    let input = input.map_err(|err| match err.kind() {
        io::ErrorKind::InvalidInput => Failure::usage(err.to_string()),
        _ => Failure::io(format!("cannot read the input: {err}")),
    })?;

    if fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0) {
        return Err(Failure::missing(
            "use an unprivileged account with a delegated cgroup",
        ));
    }
    verifier::check_bubblewrap().map_err(|err| Failure::missing(err.to_string()))?;
    verifier::toolchain(&root).map_err(|err| Failure::missing(format!("Lean toolchain: {err}")))?;
    verifier::check_parent(&cgroup)
        .map_err(|err| Failure::missing(format!("cgroup parent: {err}")))?;

    let digest = sha256::hex(&input);
    let size = input.len() as u64;
    let report = verifier::run(&options, input).map_err(|err| match err.kind() {
        io::ErrorKind::PermissionDenied => {
            Failure::missing(format!("the cgroup parent is not delegated: {err}"))
        }
        _ => Failure::io(err.to_string()),
    })?;
    let outcome = report.outcome.label_and_code().0;
    let millis = |d: std::time::Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
    let elapsed = millis(report.elapsed);
    let scope = "process outcome only; run lake comparator to accept a proof";
    let text = format!(
        "outcome={outcome} elapsed_ms={elapsed} oom_kills={}\n{scope}\n",
        report.oom_kills
    );
    let fields = vec![
        ("outcome", outcome.into()),
        ("elapsed_ms", elapsed.into()),
        ("oom_kills", report.oom_kills.into()),
        ("input_sha256", digest.into()),
        ("input_bytes", size.into()),
        ("memory_mib", (options.memory_bytes / 1024 / 1024).into()),
        ("timeout_ms", millis(options.timeout).into()),
        ("scope", scope.into()),
    ];
    Ok(Report::verdict(outcome == "exited_zero", fields, text))
}

// Returns only if it could not start: the server runs until the process is stopped.
fn serve_ui(args: &Args) -> Result<u8, Failure> {
    if args.value("--host").is_some_and(|h| h != "127.0.0.1") {
        return Err(Failure::usage("--host must be 127.0.0.1"));
    }
    let port = match args.value("--port") {
        Some(value) => value
            .to_str()
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| Failure::usage("--port must be 0..65535"))?,
        None => 8765,
    };
    let source = match (args.has("--demo"), args.value("--snapshot")) {
        (true, Some(_)) => return Err(Failure::usage("use --demo or --snapshot, not both")),
        (true, None) => ui::Source::Demo,
        (false, Some(file)) => ui::Source::File(file.into()),
        (false, None) => ui::Source::File(state_dir().join("snapshot.json")),
    };
    let listener = ui::bind(port)
        .map_err(|err| Failure::io(format!("cannot listen on 127.0.0.1:{port}: {err}")))?;
    let port = listener
        .local_addr()
        .map_err(|err| Failure::io(err.to_string()))?
        .port();
    let url = format!("http://127.0.0.1:{port}/");
    if args.has("--json") {
        out(&object("ui", "pass", 0, vec![("url", url.into())]));
    } else {
        out(&format!("cockpit: {url}\n"));
    }
    ui::serve(listener, source);
    Ok(0)
}

fn audit_report(args: &Args) -> Result<Report, Failure> {
    let path = args.positional.first().map_or(Path::new("."), Path::new);
    let done = audit::run(path).map_err(|err| match err {
        audit::Error::GitMissing => Failure::missing("git was not found"),
        audit::Error::NotWorkTree(why) => Failure::config(format!("not a git work tree: {why}")),
        audit::Error::Io(why) => Failure::io(why),
    })?;
    let mut text = done.findings.join("\n");
    if text.is_empty() {
        text = "audit: ok".to_string();
    }
    text.push('\n');
    let passed = done.findings.is_empty();
    let findings = done.findings.into_iter().map(Value::from).collect();
    let fields = vec![
        ("files", (done.files as u64).into()),
        ("bytes", done.bytes.into()),
        ("findings", Value::Arr(findings)),
    ];
    Ok(Report::verdict(passed, fields, text))
}

fn init_report(args: &Args) -> Result<Report, Failure> {
    let agent = match args.value("--agent") {
        Some(agent) => agent.to_string_lossy().into_owned(),
        None => "all".to_string(),
    };
    let dir = args.value("--dir").map_or(Path::new("."), Path::new);
    let dry_run = args.has("--dry-run");
    let planned = init::run(&agent, dir, dry_run).map_err(|err| match err {
        init::Error::Config(why) => Failure::config(why),
        init::Error::Io(why) => Failure::io(why),
    })?;
    let mut text = String::new();
    let mut files = Vec::new();
    for item in &planned {
        text += &format!("{:<9} {}\n", item.action, item.path);
        if dry_run {
            text += &String::from_utf8_lossy(&item.content);
            text.push('\n');
        }
        files.push(Value::obj([
            ("path", item.path.into()),
            ("action", item.action.into()),
        ]));
    }
    let fields = vec![("dry_run", dry_run.into()), ("files", Value::Arr(files))];
    Ok(Report::verdict(true, fields, text))
}

fn help_text(command: Option<&Command>) -> String {
    if let Some(c) = command {
        return format!("Usage: conjection {}\n\n{}\n", c.usage, c.summary);
    }
    let mut text = String::from("Usage: conjection [--no-color] <command> ...\n\nCommands:\n");
    for c in &COMMANDS {
        text += &format!("  {:<12} {}\n", c.name, c.summary);
    }
    text +=
        "\n  -h, --help     help, also: conjection <command> --help\n  -V, --version  version\n";
    text += "\nExit codes: 0 pass, 1 check failed, 2 usage or configuration error, 3 missing dependency.\n";
    text
}

fn find(name: &OsStr) -> Result<&'static Command, Failure> {
    COMMANDS.iter().find(|c| name == c.name).ok_or_else(|| {
        let shown = name.to_string_lossy();
        Failure::usage(format!("unknown command {shown}; see conjection --help"))
    })
}

fn say(text: &str) -> u8 {
    out(text);
    0
}

struct Wrapped {
    json: bool,
    tools_dir: Option<OsString>,
    passed: Vec<OsString>,
}

// Only --tools-dir and --json are the wrapper's. Everything else goes to the tool untouched.
fn unwrap_bridge(tokens: &[OsString]) -> Result<Wrapped, Failure> {
    let mut wrapped = Wrapped {
        json: false,
        tools_dir: None,
        passed: Vec::new(),
    };
    let mut rest = tokens.iter();
    while let Some(token) = rest.next() {
        let (name, inline) = split_flag(token);
        if token == "--" {
            wrapped.passed.push(token.clone());
            wrapped.passed.extend(rest.by_ref().cloned());
        } else if token == "--json" {
            if std::mem::replace(&mut wrapped.json, true) {
                return Err(Failure::usage("--json given twice"));
            }
        } else if name == "--tools-dir" {
            let value = take_value("--tools-dir", inline, &mut rest)?;
            if wrapped.tools_dir.replace(value).is_some() {
                return Err(Failure::usage("--tools-dir given twice"));
            }
        } else {
            wrapped.passed.push(token.clone());
        }
    }
    Ok(wrapped)
}

fn run_bridge(command: &str, script: &str, tokens: &[OsString]) -> u8 {
    let wrapped = match unwrap_bridge(tokens) {
        Ok(wrapped) => wrapped,
        Err(failure) => return fail(command, tokens.iter().any(|t| t == "--json"), &failure),
    };
    let json = wrapped.json;
    let finished = bridge::locate(wrapped.tools_dir, script).and_then(|dir| {
        bridge::require_withdrawn(&dir, script)?;
        if !json {
            return bridge::inherit(dir, script, &wrapped.passed);
        }
        let output = bridge::capture(dir, script, &wrapped.passed)?;
        let exit = bridge::exit_code(output.status.code());
        let status = match exit {
            0 => "pass",
            1 => "fail",
            _ => "error",
        };
        let text = |bytes: &[u8]| Value::from(String::from_utf8_lossy(bytes).into_owned());
        let mut fields = vec![
            ("tool", script.into()),
            ("stdout", text(&output.stdout)),
            ("stderr", text(&output.stderr)),
        ];
        if exit == 2 {
            fields.push(error_field("USAGE", "the tool rejected its arguments"));
        }
        out(&object(command, status, exit, fields));
        Ok(exit)
    });
    finished.unwrap_or_else(|failure| fail(command, json, &failure))
}

/// Runs one command line (without the program name) and returns the exit code.
pub fn run(args: &[OsString]) -> u8 {
    // The verifier re-executes this binary as its placement worker, before anything else.
    if let [mode, leaf, root] = args {
        if mode == verifier::WORKER {
            if let Err(err) = verifier::worker(Path::new(leaf), Path::new(root)) {
                complain(&err.to_string());
            }
            return 2;
        }
    }

    let (mut no_color, mut help, mut version) = (false, false, false);
    let mut rest = args;
    while let Some((first, tail)) = rest.split_first() {
        let seen = match first.to_str() {
            Some("--no-color") => &mut no_color,
            Some("--help" | "-h") => &mut help,
            Some("--version" | "-V") => &mut version,
            _ => break,
        };
        if std::mem::replace(seen, true) {
            let shown = first.to_string_lossy();
            let json = tail.iter().any(|t| t == "--json");
            return fail("", json, &Failure::usage(format!("{shown} given twice")));
        }
        rest = tail;
    }
    let json = rest.iter().any(|t| t == "--json");
    let Some((name, tokens)) = rest.split_first() else {
        return if help {
            say(&help_text(None))
        } else if version {
            say(&format!("conjection {}\n", env!("CARGO_PKG_VERSION")))
        } else {
            let failure = Failure::usage("missing command; see conjection --help");
            fail("", json, &failure)
        };
    };
    let command = match find(name) {
        Ok(command) => command,
        Err(failure) => return fail(&name.to_string_lossy(), json, &failure),
    };
    if version {
        let failure = Failure::usage("--version takes no command");
        return fail(command.name, json, &failure);
    }
    if help {
        return say(&help_text(Some(command)));
    }
    if let Some(script) = bridge::script(command.name) {
        return run_bridge(command.name, script, tokens);
    }
    let positional = usize::from(matches!(
        command.name,
        "verify" | "audit" | "completions" | "help"
    ));
    let parsed = match parse(command, tokens, positional) {
        Ok(parsed) => parsed,
        Err(failure) => return fail(command.name, json, &failure),
    };
    if parsed.has("--help") {
        return say(&help_text(Some(command)));
    }
    let report = match command.name {
        "help" => match parsed.positional.first().map(|n| find(n)).transpose() {
            Ok(topic) => return say(&help_text(topic)),
            Err(failure) => Err(failure),
        },
        "completions" => {
            let shell = parsed.positional.first().and_then(|s| s.to_str());
            match shell.and_then(completions::script) {
                Some(script) => return say(&script),
                None => Err(Failure::usage("completions needs bash, zsh or fish")),
            }
        }
        "doctor" => {
            let color = !no_color
                && io::stdout().is_terminal()
                && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
            Ok(doctor_report(color))
        }
        "verify" => verify(&parsed),
        "ui" => match serve_ui(&parsed) {
            Ok(exit) => return exit,
            Err(failure) => Err(failure),
        },
        "audit" => audit_report(&parsed),
        "init" => init_report(&parsed),
        _ => Err(Failure::usage("unknown command")),
    };
    match report {
        Ok(report) => {
            if parsed.has("--json") {
                let fields = report.fields;
                out(&object(command.name, report.status, report.exit, fields));
            } else {
                out(&report.text);
            }
            report.exit
        }
        Err(failure) => fail(command.name, json, &failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Vec<OsString> {
        text.split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn flags_accept_both_spellings_and_nothing_else() {
        let init = find(OsStr::new("init")).unwrap();
        let args = parse(init, &line("--agent=claude --dir x --dry-run"), 0).unwrap();
        assert_eq!(args.value("--agent"), Some(OsStr::new("claude")));
        assert_eq!(args.value("--dir"), Some(OsStr::new("x")));
        assert!(args.has("--dry-run"));
        for bad in [
            "--agent",
            "--agent=",
            "--agent --dry-run",
            "--dry-run=1",
            "--dry-run --dry-run",
            "--dir a --dir b",
            "--nope",
            "-x",
            "extra",
        ] {
            assert!(parse(init, &line(bad), 0).is_err(), "{bad}");
        }
    }

    #[test]
    fn usage_errors_exit_two() {
        for bad in [
            "",
            "nope",
            "--nope",
            "doctor --nope",
            "completions tcsh",
            "help nope",
            "ui --host elsewhere",
            "ui --demo --snapshot x",
            "init --agent vim",
            "grade --json --json",
        ] {
            assert_eq!(run(&line(bad)), 2, "{bad}");
        }
        assert_eq!(run(&line("--version")), 0);
    }
}
