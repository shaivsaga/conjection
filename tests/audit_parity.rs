//! conjection::audit against lean-aci/audit_tree.py on random trees with planted violations.
//! Payloads are split with concat! so this file passes the audit it tests.
#![forbid(unsafe_code)]

mod common;

use common::{cases, hex, python, repo, run, unhex, Rng, Scratch};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

const SEED: u64 = 0xA0D17;
type Files = BTreeMap<String, Vec<u8>>;

const LEAKS: &[&str] = &[
    concat!("/ho", "me/someone/x"),
    concat!("/Us", "ers/a"),
    concat!("/ro", "ot/.ssh"),
    concat!("/mn", "t/d"),
    concat!("/run/us", "er/1000"),
    concat!("/HO", "ME/x"),
    concat!("/ho", "me/é"),
    concat!("/ho", "me/ "),
    concat!("c:\\Us", "ers\\bob"),
    concat!("C:\\us", "ERS\\"),
    concat!("/Uſ", "ers/a"),
    concat!("someone", "@", "example.org"),
    concat!("é", "@", "exämple.org"),
    concat!("a.b+c%d", "@", "mail.example.co.uk"),
    concat!("a", "@", "b.c"),
    concat!("x", "@", "b.co2"),
    concat!("\u{212a}", "@", "example.org"),
    concat!("10.0", ".0.7"),
    concat!("127.0", ".0.1"),
    concat!("127.0", ".0.10"),
    concat!("1127.0", ".0.1"),
    concat!("1.2.3", ".4.5"),
    concat!("٣.1.1", ".1"),
    concat!("db.inte", "rnal"),
    concat!("x.LA", "N"),
    concat!("x.co", "rp,"),
    concat!("x.intr", "anets"),
    concat!("h.localdom", "ain"),
    concat!("-----BEGIN RSA PRIV", "ATE KEY-----"),
    concat!("-----begin priv", "ate key"),
    concat!("AK", "IAABCDEFGHIJKLMNOP"),
    concat!("AS", "IA0123456789ABCDEF"),
    concat!("AK", "IAABCDEFGHIJKLMNO"),
    concat!("gh", "p_abcdefghij0123456789"),
    concat!("github_", "pat_abcdefghij0123456789"),
    concat!("gl", "pat-abcdefghij0123456789"),
    concat!("s", "k-abcdefghij-0123456789"),
    concat!("xo", "xb-abcdefghij0123456789"),
    concat!("és", "k-abcdefghij0123456789"),
    concat!("ey", "Jhbg.eyJzdWI.sig_-x"),
];

const SOUP: &[&str] = &[
    "/",
    "\\",
    ".",
    "-",
    "_",
    "@",
    "%",
    "+",
    ":",
    " ",
    "\t",
    "0",
    "1",
    "7",
    "12",
    "127.0.0.",
    "a",
    "b",
    "Z",
    "k",
    "s",
    "é",
    "ſ",
    "\u{212a}",
    "٣",
    "𝔘",
    "\u{a0}",
    "\u{3000}",
    "home",
    "Users",
    "root",
    "mnt",
    "run",
    "user",
    "c:",
    "lan",
    "corp",
    "internal",
    "org",
    "co",
    "AKIA",
    "ABCDEFGH",
    "gh",
    "p_",
    "sk-",
    "xox",
    "eyJ",
    "BEGIN ",
    "PRIVATE KEY",
    "-----",
    "http:",
    "https:",
    "www.w3.org/2000/svg",
    "example.",
    "(",
    ")",
    "[",
    "]",
    "#",
    "\"",
    "'",
    "--",
    "CONJECTION_",
    "export ",
    "X",
    "=",
    "`",
];

const BREAKS: &[&str] = &[
    "\n", "\n", "\n", "\r\n", "\r", "\u{b}", "\u{c}", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}",
    "\u{2028}", "\u{2029}", "\u{1f}", "\t",
];

fn soup(rng: &mut Rng) -> String {
    let n = rng.below(10);
    (0..n).map(|_| *rng.pick(SOUP)).collect()
}

/// Lines of filler, soup and leaks joined by every separator Python knows.
fn noise(rng: &mut Rng, leaks: bool) -> String {
    let mut text = String::new();
    for _ in 0..rng.below(8) {
        match rng.below(10) {
            0..=2 if leaks => text += &format!("{}{}{}", soup(rng), rng.pick(LEAKS), soup(rng)),
            3..=4 if leaks => text += &soup(rng),
            5 => text += "Ünïcode — 漢字 𝔘 text",
            _ => text += "plain words only",
        }
        text += rng.pick(BREAKS);
    }
    text
}

fn put(files: &mut Files, name: &str, body: impl AsRef<[u8]>) {
    files.insert(name.to_string(), body.as_ref().to_vec());
}

fn append(files: &mut Files, name: &str, body: &str) {
    files
        .entry(name.to_string())
        .or_default()
        .extend_from_slice(body.as_bytes());
}

fn python_statement(rng: &mut Rng, stdlib: &[String]) -> String {
    let module = match rng.below(4) {
        0 => rng
            .pick(&["requests", "yaml", "numpy", "délta", "local_mod", "helper"])
            .to_string(),
        _ => rng.pick(stdlib).clone(),
    };
    let m = module.as_str();
    let n = rng.below(1000);
    match rng.below(24) {
        0 => format!("import {m}\n"),
        1 => format!("from {m} import a\n"),
        2 => format!("from {m}.sub import (a,\n    b as c)\n"),
        3 => format!("import os.path as p, {m}.sub as q, sys\n"),
        4 => format!("def f{n}():\n    from {m} import a\n"),
        5 => format!("x = 1; import {m}\n"),
        6 => format!("if x: import {m}\n"),
        7 => format!(
            "try:\n    import {m}\nexcept ImportError:\n    import requests\nelse: import {m}\n"
        ),
        8 => format!("class C{n}: import {m}\n"),
        9 => "from . import requests\nfrom .yaml import a\nfrom ..numpy import b\n".into(),
        10 => format!("s = 'import {m}'  # import requests\n"),
        11 => format!("s = \"\"\"\nimport {m}\n  from yaml import a\n\"\"\"\n"),
        // A bytes literal may hold ASCII only.
        12 => format!(
            "s = r{}'''\\\nimport {m}\n'''\n",
            if m.is_ascii() { "b" } else { "" }
        ),
        13 => format!("s = f'{{x!r:>{{w}}}} import {m} {{y[\"k\"]}}'\n"),
        14 => format!("# coding comment: import {m}\n"),
        15 => format!("from \\\n    {m} import a\n"),
        16 => format!("import \\\n    {m}\n"),
        17 => "def g():\n    raise ValueError from None\n".into(),
        18 => "def h():\n    yield from range(3)\n".into(),
        19 => format!("v = {{'a': 1, 'b': x[1:2]}}\nw = lambda: 0; import {m}\n"),
        20 => format!("while x:\n    pass\nelse:\n    import {m}\n"),
        21 => format!("with open(x) as h: import {m}\n"),
        22 => format!("match x:\n    case 1: import {m}\n"),
        _ => format!("y = (1 +\n     2)\nimport {m}  # trailing\n"),
    }
}

const ADR: &str = "# 1. Title\n\n## Status\nAccepted\n\n## Context\nc\n\n## Decision\nd\n\n## Positive consequences\np\n\n## Negative consequences\nn\n";
const CARGO: &str = "[package]\nname = \"c\"\n\n[lints.rust]\nunsafe_code = \"forbid\"\n\n[dependencies]\nsub = { path = \"sub\" }\n";

/// A tree without a single finding.
fn base(version: &str) -> Files {
    let mut files = Files::new();
    put(&mut files, "README.md", format!("**v{version} · x**\n\n[log](CHANGELOG.md) [adr](docs/adrs/0001-a.md) `--known-flag` `--locked`\nSet CONJECTION_KNOWN.\n"));
    put(
        &mut files,
        "CHANGELOG.md",
        format!("# Changelog\n\n## [{version}] - Unreleased\n"),
    );
    put(&mut files, "docs/adrs/0001-a.md", ADR);
    put(&mut files, "Cargo.toml", CARGO);
    put(
        &mut files,
        "sub/Cargo.toml",
        "[lints.rust]\nunsafe_code = \"forbid\"\n[dependencies]\n",
    );
    put(&mut files, "tool.py", "import os\nimport local_mod\nimport helper\nflag = '--known-flag'\nos.environ.get('CONJECTION_KNOWN')\n");
    put(
        &mut files,
        "pkg/local_mod.py",
        "from __future__ import annotations\n",
    );
    put(&mut files, "helper.py", "");
    put(
        &mut files,
        "page.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>\n",
    );
    files
}

fn mutate(files: &mut Files, rng: &mut Rng, stdlib: &[String]) {
    match rng.below(14) {
        0 => {
            let name = *rng.pick(&[
                "target/x",
                "a/target/b",
                "__pycache__/m",
                "scratch/n",
                "checks/o",
                "x.olean",
                "d/x.pyc",
                "run.log",
                "rows.jsonl",
                "attestation.json",
                "b/RECEIPT.md",
                "lean-credit.md",
                ".env",
                "c/.env.local",
                "targets/x",
                "x.log.txt",
                "a.LOG",
                "my.env",
                "receipt.md",
            ]);
            put(files, name, "x\n");
        }
        1 => {
            let mut bytes = b"ok\n".to_vec();
            let bad: &[u8] = rng.pick(&[
                &b"\xff\xfe"[..],
                b"\xc0\xaf",
                b"\xed\xa0\x80",
                b"\xf4\x90\x80\x80",
                b"\xe2\x82",
                b"\x80",
                b"\xef\xbb\xbf",
                b"\x00",
            ]);
            bytes.extend_from_slice(bad);
            let name = *rng.pick(&["blob", "bad.md", "bad.py.bin", "img.png"]);
            put(files, name, bytes);
        }
        2..=4 => {
            let name = *rng.pick(&[
                "notes.txt",
                "README.md",
                "src/é file.rs",
                "ü/データ.cfg",
                "a b.toml",
                "tests/t.rs",
            ]);
            let text = noise(rng, true);
            append(files, name, &text);
        }
        5 => {
            let name = *rng.pick(&["p.html", "s.css", "a.js", "page.svg", "a.txt", "h.HTML"]);
            let url = *rng.pick(&[
                "<script src=\"//cdn.example.org/x.js\">",
                "@import \"https://fonts.example.org/x\";",
                "HTTP://A.BC",
                "http://www.w3.org/2000/svg",
                "//www.w3.org/2000/svgx.y",
                "http://www.w3.org/1999/xhtml",
                "// comment. words",
                "//a-b.c",
                "//é.fr",
                "url(//x.y)",
                "//ſ.de",
                "http://localhost/x",
            ]);
            append(files, name, &format!("{}{url}{}\n", soup(rng), soup(rng)));
        }
        6 => {
            let name = *rng.pick(&["new.py", "d/test_x.py", "tool.py"]);
            let mut body = String::new();
            for _ in 0..1 + rng.below(5) {
                body += &python_statement(rng, stdlib);
            }
            if rng.chance(20) {
                body = body.replace('\n', rng.pick(&["\r\n", "\r"]));
            }
            append(files, name, &body);
        }
        7 => {
            let header = *rng.pick(&[
                "[dependencies]",
                "[dev-dependencies]",
                "[build-dependencies]",
                "[dependencies.serde]",
                "[dev-dependencies.x]",
                "[target.'cfg(unix)'.dependencies]",
                "[workspace.dependencies]",
                "[[bin]]",
                "[features]",
                "[patch.crates-io]",
                "  [dependencies]",
                "[dependencies] # c",
            ]);
            let mut table = format!("{header}{}", rng.pick(&["\n", "\n", "\r\n"]));
            for _ in 0..rng.below(4) {
                table += *rng.pick(&[
                    "serde = \"1\"",
                    "version = \"1\"",
                    "sub = { path = \"sub\" }",
                    "sub = { path = \"./sub\" }",
                    "out = { path = \"../sub\" }",
                    "out = { path = \"../../x\" }",
                    "gone = { path = \"gone\" }",
                    "sub = {path=\"sub\"}",
                    "sub = { path = \"sub\", version = \"1\" }",
                    "  sub = { path = \"sub\" }  ",
                    "# serde = \"1\"",
                    "   # c",
                    "",
                    "sub = { path = \"sub\" } # why",
                    "\u{a0}",
                    "root = { path = \"sub/..\" }",
                    "é = { path = \"sub\" }",
                ]);
                table += *rng.pick(&["\n", "\n", "\r\n", "\u{2028}", "\r"]);
            }
            let name = *rng.pick(&[
                "Cargo.toml",
                "x/Cargo.toml",
                "sub/Cargo.toml",
                "MyCargo.toml",
            ]);
            let lint = *rng.pick(&[
                "unsafe_code = \"forbid\"\n",
                "unsafe_code = \"forbid\"\r\n",
                " unsafe_code = \"forbid\"\n",
                "unsafe_code = \"deny\"\n",
                "",
                "unsafe_code = \"forbid\"\n",
            ]);
            if name.starts_with('x') {
                put(files, "x/sub/Cargo.toml", "unsafe_code = \"forbid\"\n");
            }
            let body = if rng.chance(50) {
                format!("[lints.rust]\n{lint}{table}")
            } else {
                format!("{table}{lint}")
            };
            put(files, name, body);
        }
        8 => {
            let link = *rng.pick(&[
                "gone.md",
                "docs/gone.md",
                "CHANGELOG.md",
                "./CHANGELOG.md",
                "CHANGELOG.md#v1",
                "docs//adrs/0001-a.md",
                "docs/adrs/../adrs/0001-a.md",
                "../README.md",
                "../../etc/x",
                "docs/",
                "docs",
                "http://example.org/a",
                "https://example.org",
                "HTTP://example.org",
                "mailto:x",
                "#top",
                "a b.md",
                "gone.md \"t\"",
                "é.md",
                "x\u{a0}y",
                "",
                "/README.md",
                "Cargo.toml)",
                "readme.md",
            ]);
            let name = *rng.pick(&["README.md", "docs/a.md", "docs/adrs/0001-a.md", "d/e/f.md"]);
            append(
                files,
                name,
                &format!("{}[x]({link}) [y]( {link}){}", soup(rng), rng.pick(BREAKS)),
            );
        }
        9 => {
            let flag = *rng.pick(&[
                "--no-such-flag",
                "--known-flag",
                "--known",
                "--known-flag-x",
                "--release",
                "--git",
                "--path",
                "--all-targets",
                "--workspace",
                "--offline",
                "--a",
                "--ab",
                "a--bc",
                "---dash",
                "--Cap",
                "--in_tests",
                "--in_test_file",
                "--in_audit",
                "--é",
                "--x1y",
            ]);
            let text = format!("`{flag}` {}{flag}\n", soup(rng));
            append(files, rng.pick(&["README.md", "docs/a.md"]), &text);
            put(
                files,
                "tests/only.rs",
                "// --in_tests CONJECTION_TESTONLY\nenviron.get('CONJECTION_TESTONLY')\n",
            );
            put(files, "test_only.py", "a = '--in_test_file'\n");
            put(files, "lean-aci/audit_tree.py", "a = '--in_audit'\n");
            put(files, "src/audit.rs", "// --in_audit\n");
        }
        10 => {
            let var = *rng.pick(&[
                "CONJECTION_NONE",
                "CONJECTION_KNOWN",
                "CONJECTION_OS",
                "CONJECTION_TESTONLY",
                "FC_REV",
                "HOME",
                "CONJECTION_",
                "xCONJECTION_A",
                "CONJECTION_A1",
            ]);
            let line = match rng.below(4) {
                0 => format!("export {var}=x\n"),
                1 => format!("  export {var}=x\n"),
                2 => format!("Set `{var}`.{}", rng.pick(BREAKS)),
                _ => format!("{}export {var}\n", rng.pick(BREAKS)),
            };
            append(files, "README.md", &line);
            put(files, "lib.rs", "std::env::var_os(\"CONJECTION_OS\");\n");
        }
        11 => {
            let section = *rng.pick(&[
                "## Status",
                "## Context",
                "## Decision",
                "## Positive consequences",
                "## Negative consequences",
            ]);
            let body = match rng.below(4) {
                0 => ADR.replace(section, "## Other"),
                1 => ADR.replace('\n', "\r\n"),
                2 => ADR.replace(&format!("{section}\n"), &format!("{section} \n")),
                _ => soup(rng),
            };
            put(
                files,
                rng.pick(&["docs/adrs/0002-b.md", "x/adrs/y.md", "docs/adrs/0001-a.md"]),
                body,
            );
        }
        12 => {
            let name = *rng.pick(&["README.md", "CHANGELOG.md"]);
            let text = *rng.pick(&[
                "# x\n",
                "## [9.9.9]\n",
                "**v9.9.9**",
                "**v1.2** x",
                "## [1.2.3]x\r\n",
                "text\r## [1.2.3]\n",
                "**v1.2.3é**",
                "**v1.2.3a**",
                "## [١.2.3]\n",
                "",
            ]);
            if rng.chance(50) {
                files.remove(name);
            } else {
                put(files, name, text);
            }
        }
        _ => {
            let text = noise(rng, true);
            append(files, "main.py.txt", &text);
        }
    }
}

fn checksums(files: &Files) -> Vec<u8> {
    files
        .iter()
        .filter(|(name, _)| name.as_str() != "SHA256SUMS.txt")
        .flat_map(|(name, body)| {
            format!("{}  {name}\n", conjection::sha256::hex(body)).into_bytes()
        })
        .collect()
}

fn tree(rng: &mut Rng, stdlib: &[String]) -> (Files, bool) {
    let mut files = base(&format!(
        "{}.{}.{}",
        rng.below(3),
        rng.below(20),
        rng.below(9)
    ));
    let clean = rng.chance(15);
    if clean {
        for _ in 0..rng.below(4) {
            let name = format!("docs/n{}.md", rng.below(9));
            let text = noise(rng, false);
            append(&mut files, &name, &text);
        }
    } else {
        for _ in 0..1 + rng.below(6) {
            mutate(&mut files, rng, stdlib);
        }
    }
    let mut sums = checksums(&files);
    match if clean { 99 } else { rng.below(20) } {
        0 => sums.extend_from_slice(b"0  extra\n"),
        1 => sums[0] ^= 1,
        2 => sums.clear(),
        3 => return (files, false),
        _ => {}
    }
    files.insert("SHA256SUMS.txt".into(), sums);
    (files, clean)
}

fn stdlib() -> Vec<String> {
    python(
        "import sys\nprint('\\n'.join(sorted(sys.stdlib_module_names)))",
        &[],
        b"",
    )
    .lines()
    .map(str::to_string)
    .collect()
}

const BATCH: &str = r#"
import sys
sys.path.insert(0, 'lean-aci')
import audit_tree
files = {}
for line in sys.stdin:
    line = line.rstrip('\n')
    if line == '-':
        try:
            print('ok', *[f.encode().hex() for f in audit_tree.audit(files)])
        except SyntaxError as err:
            print('syntax', str(err).encode().hex())
        files = {}
    else:
        name, body = line.split(' ')
        files[bytes.fromhex(name).decode()] = bytes.fromhex(body)
"#;

const RULES: &[&str] = &[
    "adr",
    "artifact",
    "checksum",
    "credential",
    "dead-link",
    "dependency",
    "email",
    "encoding",
    "lint-policy",
    "network",
    "private-path",
    "remote-asset",
    "unknown-flag",
    "unread-variable",
    "version",
];

fn rust_audit(files: &Files) -> Vec<String> {
    conjection::audit::audit(files)
}

#[test]
fn library_matches_python_on_random_trees() {
    let count = cases(1500);
    let stdlib = stdlib();
    let mut trees = Vec::new();
    let mut wire = String::new();
    for case in 0..count {
        let (files, clean) = tree(&mut Rng::new(SEED, case as u64), &stdlib);
        for (name, body) in &files {
            wire += &format!("{} {}\n", hex(name.as_bytes()), hex(body));
        }
        wire += "-\n";
        trees.push((files, clean));
    }
    let answer = python(BATCH, &[], wire.as_bytes());
    let lines: Vec<_> = answer.lines().collect();
    assert_eq!(lines.len(), count);
    let mut fired = BTreeSet::new();
    let mut bad = Vec::new();
    let mut cleans = 0;
    for (case, ((files, clean), line)) in trees.iter().zip(&lines).enumerate() {
        let mut words = line.split_whitespace();
        assert_eq!(
            words.next(),
            Some("ok"),
            "seed {SEED:#x} case {case}: generator wrote invalid Python: {line}"
        );
        let expected: Vec<String> = words
            .map(|w| String::from_utf8(unhex(w)).unwrap())
            .collect();
        for finding in &expected {
            fired.insert(finding.split(' ').next().unwrap().to_string());
        }
        if *clean {
            assert!(
                expected.is_empty(),
                "seed {SEED:#x} case {case}: clean tree has findings {expected:?}"
            );
            cleans += 1;
        }
        let got = rust_audit(files);
        if got != expected {
            bad.push((case, got, expected));
        }
    }
    if let Some((case, got, expected)) = bad.first() {
        let only = |a: &[String], b: &[String]| {
            a.iter()
                .filter(|f| !b.contains(f))
                .cloned()
                .collect::<Vec<_>>()
        };
        let (files, _) = &trees[*case];
        let named: Vec<_> = files
            .iter()
            .filter(|(name, _)| {
                only(got, expected)
                    .iter()
                    .chain(only(expected, got).iter())
                    .any(|f| f.contains(name.as_str()))
            })
            .map(|(name, body)| (name, String::from_utf8_lossy(body)))
            .collect();
        panic!(
            "{} of {count} trees differ; first: seed {SEED:#x} case {case}\nrust only: {:?}\npython only: {:?}\nfiles: {named:?}",
            bad.len(),
            only(got, expected),
            only(expected, got)
        );
    }
    let missing: Vec<_> = RULES.iter().filter(|r| !fired.contains(**r)).collect();
    assert!(missing.is_empty(), "rules that never fired: {missing:?}");
    assert!(cleans >= 50);
    println!(
        "audit: {count} trees, {cleans} clean, {} rules fired, 0 differences",
        fired.len()
    );
}

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@invalid",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn binary_matches_python_on_real_work_trees() {
    let count = cases(500) / 16;
    let stdlib = stdlib();
    let scratch = Scratch::new("audit");
    let mut seen = BTreeSet::new();
    for case in 0..count {
        let rng = &mut Rng::new(SEED ^ 0x9117, case as u64);
        let (mut files, _) = tree(rng, &stdlib);
        let root = scratch.path().join(case.to_string());
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        if rng.chance(50) {
            put(&mut files, ".gitignore", "ignored/\n");
            put(&mut files, "ignored/secret.log", "x");
        }
        // A name that is a file in one plant and a directory in another cannot exist on disk.
        for (name, body) in &files {
            let path = root.join(name);
            if std::fs::create_dir_all(path.parent().unwrap()).is_ok() {
                let _ = std::fs::write(path, body);
            }
        }
        if rng.chance(40) {
            let (target, name) = *rng.pick(&[
                ("README.md", "link.md"),
                ("/etc/hostname", "out"),
                ("gone", "dangling"),
                ("docs", "dirlink"),
                (".", "self"),
            ]);
            std::os::unix::fs::symlink(target, root.join(name)).unwrap();
        }
        if rng.chance(30) {
            run(Command::new("mkfifo").arg(root.join("pipe")), b"");
        }
        git(&root, &["add", "-A"]);
        let subject = *rng.pick(&[
            "fix: x",
            "feat(a/b)!: y",
            "docs: é",
            "Update files",
            "fix:",
            "feat: ",
            "chore(ü): x",
        ]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", subject]);
        if rng.chance(50) {
            std::fs::write(root.join("untracked.txt"), noise(rng, true)).unwrap();
        }
        if rng.chance(20) {
            let _ = std::fs::remove_file(root.join("helper.py"));
        }
        let script = repo().join("lean-aci/audit_tree.py");
        let python = run(
            Command::new("python3")
                .arg("-B")
                .arg(script)
                .arg("--root")
                .arg(&root),
            b"",
        );
        let mine = run(
            Command::new(env!("CARGO_BIN_EXE_conjection"))
                .arg("audit")
                .arg(&root),
            b"",
        );
        let text = String::from_utf8_lossy(&python.stdout).into_owned();
        assert_eq!(
            (
                mine.status.code(),
                String::from_utf8_lossy(&mine.stdout).into_owned()
            ),
            (python.status.code(), text.clone()),
            "seed {SEED:#x} work tree {case}: {}",
            String::from_utf8_lossy(&mine.stderr)
        );
        seen.extend(
            text.lines()
                .filter_map(|l| l.split(' ').next())
                .map(str::to_string),
        );
    }
    for rule in ["symlink", "commit-subject"] {
        assert!(seen.contains(rule), "{rule} never fired");
    }
    println!("audit: {count} real work trees, identical output");
}
