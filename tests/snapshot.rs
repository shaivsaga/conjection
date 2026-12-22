//! Snapshot files served by `conjection ui --snapshot`, against serve_readonly.read_snapshot.
#![forbid(unsafe_code)]

mod common;

use common::{cases, hex, python, run, Rng, Scratch};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const SEED: u64 = 0x54A9;
const MAX: usize = 2 * 1024 * 1024;

#[derive(Clone)]
enum J {
    /// Written as is: null, true, numbers and anything broken.
    Raw(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

fn quote(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write(value: &J, gap: &str, out: &mut String) {
    match value {
        J::Raw(text) => out.push_str(text),
        J::Str(text) => quote(text, out),
        J::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(gap);
                write(item, gap, out);
            }
            out.push(']');
        }
        J::Obj(pairs) => {
            out.push('{');
            for (i, (key, item)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(gap);
                quote(key, out);
                out.push(':');
                write(item, gap, out);
            }
            out.push('}');
        }
    }
}

fn raw(text: impl ToString) -> J {
    J::Raw(text.to_string())
}

fn obj(pairs: Vec<(&str, J)>) -> J {
    J::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn text(rng: &mut Rng, max: usize) -> J {
    let length = match rng.below(8) {
        0 => max,
        1 => 1,
        _ => 1 + rng.below(12),
    };
    // Non-BMP characters count once against maxLength.
    let c = *rng.pick(&[
        "a", "é", "𝔘", " ", "\"", "\\", "/", "漢", "\u{7f}", "\u{2028}",
    ]);
    J::Str(c.repeat(length))
}

fn choice(rng: &mut Rng, items: &[&str]) -> J {
    J::Str(rng.pick(items).to_string())
}

fn nullable(rng: &mut Rng, value: impl FnOnce(&mut Rng) -> J) -> J {
    if rng.chance(30) {
        raw("null")
    } else {
        value(rng)
    }
}

fn utc(rng: &mut Rng) -> J {
    J::Str(format!(
        "20{:02}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        rng.below(100),
        1 + rng.below(12),
        1 + rng.below(28),
        rng.below(24),
        rng.below(60),
        rng.below(60)
    ))
}

fn count(rng: &mut Rng) -> J {
    nullable(rng, |r| {
        raw(*r.pick(&["0", "1", "17", "100000000000000000000000000000", "-0"]))
    })
}

fn amount(rng: &mut Rng) -> J {
    nullable(rng, |r| {
        raw(*r.pick(&[
            "0",
            "0.0",
            "4.2",
            "1e3",
            "2E-3",
            "188",
            "1.5e+2",
            "0.1234567890123456789",
        ]))
    })
}

fn tag(rng: &mut Rng) -> J {
    nullable(rng, |r| text(r, 120))
}

fn note(rng: &mut Rng) -> J {
    nullable(rng, |r| text(r, 400))
}

fn rows(rng: &mut Rng, row: impl Fn(&mut Rng) -> J) -> J {
    J::Arr((0..rng.below(3)).map(|_| row(rng)).collect())
}

/// A document the schema accepts.
fn document(rng: &mut Rng) -> J {
    obj(vec![
        (
            "meta",
            obj(vec![
                ("schema_version", J::Str("1.0".into())),
                ("generated_at_utc", utc(rng)),
                ("source_mode", choice(rng, &["live", "demo"])),
                ("stale_after_sec", raw(1 + rng.below(9000))),
            ]),
        ),
        (
            "sources",
            rows(rng, |r| {
                obj(vec![
                    ("name", text(r, 200)),
                    ("status", choice(r, &["OK", "UNAVAILABLE"])),
                    ("detail", note(r)),
                    ("updated_at_utc", nullable(r, utc)),
                ])
            }),
        ),
        (
            "frontier_spread",
            rows(rng, |r| {
                obj(vec![
                    ("target", text(r, 200)),
                    ("metric_unit", text(r, 80)),
                    ("baseline", amount(r)),
                    ("current_verified", nullable(r, |_| raw("-3.5"))),
                    ("target_threshold", amount(r)),
                    (
                        "status",
                        choice(r, &["VERIFIED", "ACTIVE", "FLOOR", "STALE"]),
                    ),
                    ("artifact_tag", tag(r)),
                ])
            }),
        ),
        (
            "compute_topology",
            rows(rng, |r| {
                obj(vec![
                    ("provider", text(r, 80)),
                    ("role", text(r, 200)),
                    ("instance_shape", note(r)),
                    (
                        "power_state",
                        choice(r, &["RUNNING", "STANDBY", "DEALLOCATED", "UNKNOWN"]),
                    ),
                    ("active_slots", count(r)),
                    ("budget_used", amount(r)),
                    ("budget_cap", amount(r)),
                    ("budget_unit", choice(r, &["USD", "CU", "GiB"])),
                    ("burn_rate", amount(r)),
                    ("updated_at_utc", nullable(r, utc)),
                ])
            }),
        ),
        (
            "release_channels",
            obj(vec![
                (
                    "upstream_queue",
                    obj(vec![
                        ("wip_used", count(rng)),
                        ("wip_cap", count(rng)),
                        (
                            "items",
                            rows(rng, |r| {
                                obj(vec![
                                    ("id", text(r, 80)),
                                    ("title", text(r, 200)),
                                    ("state", text(r, 80)),
                                ])
                            }),
                        ),
                    ]),
                ),
                (
                    "registry_slot",
                    obj(vec![
                        ("state", choice(rng, &["FREE", "IN_USE", "UNAVAILABLE"])),
                        ("entry", tag(rng)),
                        ("detail", note(rng)),
                    ]),
                ),
                (
                    "archived_releases",
                    nullable(rng, |r| {
                        rows(r, |r| {
                            obj(vec![
                                ("label", text(r, 200)),
                                ("doi", tag(r)),
                                ("released_at_utc", nullable(r, utc)),
                            ])
                        })
                    }),
                ),
            ]),
        ),
        (
            "hotl_ship_gate",
            rows(rng, |r| {
                obj(vec![
                    ("check_name", text(r, 200)),
                    (
                        "status",
                        choice(r, &["PASS", "PENDING", "FAIL", "UNAVAILABLE"]),
                    ),
                    ("detail", note(r)),
                    (
                        "copyable_command",
                        nullable(r, |r| choice(r, &["git status", "é -x 'y'"])),
                    ),
                ])
            }),
        ),
        (
            "round_ledger",
            rows(rng, |r| {
                obj(vec![
                    ("started_at_utc", nullable(r, utc)),
                    ("round", text(r, 80)),
                    ("lane", text(r, 80)),
                    ("edits_used", count(r)),
                    ("edits_cap", count(r)),
                    ("requests_used", count(r)),
                    ("requests_cap", count(r)),
                    (
                        "outcome",
                        choice(
                            r,
                            &[
                                "PASS", "FAIL", "RUNNING", "STANDBY", "PAUSED", "STOPPED",
                                "UNKNOWN",
                            ],
                        ),
                    ),
                    (
                        "receipt",
                        nullable(r, |r| choice(r, &["r1_receipt.json", "A-b.c", "_"])),
                    ),
                ])
            }),
        ),
    ])
}

fn bad_value(rng: &mut Rng) -> J {
    const RAWS: &[&str] = &[
        "null",
        "true",
        "false",
        "0",
        "-1",
        "5.0",
        "1.5",
        "1e2",
        "-0.0",
        "1e999",
        "-1e999",
        "NaN",
        "Infinity",
        "-Infinity",
        "01",
        "1.",
        ".5",
        "+1",
        "[]",
        "{}",
        "[null]",
        "\"\"",
        "\"2.0\"",
        "\"\\ud800\"",
        "\"\\udc00x\"",
        "\"\\ud83d\\ude00\"",
        "\"\\u0000\"",
        "\"\\x41\"",
        "\"a\\/b\"",
        "'a'",
        "tru",
        "nul",
        "\"unterminated",
    ];
    const STRINGS: &[&str] = &[
        "2026-02-30T00:00:00Z",
        "2024-02-29T00:00:00Z",
        "2026-02-29T00:00:00Z",
        "0000-01-01T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-01-01T24:00:00Z",
        "2026-01-01T00:00:60Z",
        "2026-01-01T00:00:61Z",
        "2026-01-01T00:00:00Z\n",
        "2026-01-01T00:00:00+00:00",
        "2026-1-1T0:0:0Z",
        " 2026-01-01T00:00:00Z",
        "٢٠٢٦-01-01T00:00:00Z",
        "../x",
        "a/b",
        ".hidden",
        "a b",
        "tab\there",
        "line\nbreak",
        "\u{7f}",
        "\u{85}",
        "live",
        "LIVE",
        "PASS ",
        "é",
        "PROVED",
        "1",
    ];
    match rng.below(5) {
        0 | 1 => raw(*rng.pick(RAWS)),
        2 => choice(rng, STRINGS),
        // Just past a maxLength.
        3 => {
            let c = *rng.pick(&["a", "𝔘"]);
            J::Str(c.repeat(*rng.pick(&[81, 121, 201, 401, 501, 2000])))
        }
        _ => J::Arr(vec![raw("null"); *rng.pick(&[1, 21, 31, 51, 201])]),
    }
}

/// Change one node somewhere in the tree.
fn mutate(value: &mut J, rng: &mut Rng) {
    let descend = rng.chance(80);
    match value {
        J::Obj(pairs) if !pairs.is_empty() => {
            let at = rng.below(pairs.len());
            if descend {
                return mutate(&mut pairs[at].1, rng);
            }
            match rng.below(6) {
                0 => {
                    pairs.remove(at);
                }
                1 => {
                    let key = rng
                        .pick(&[
                            "extra",
                            "",
                            "é",
                            "Meta",
                            "schema_version ",
                            "\u{0}",
                            "__proto__",
                        ])
                        .to_string();
                    let to = rng.below(pairs.len() + 1);
                    pairs.insert(to, (key, bad_value(rng)));
                }
                2 => {
                    let copy = pairs[at].clone();
                    pairs.push(copy);
                }
                3 => pairs.reverse(),
                4 => pairs[at].0 = rng.pick(&["x", "status", "meta"]).to_string(),
                _ => pairs[at].1 = bad_value(rng),
            }
        }
        J::Arr(items) if !items.is_empty() => {
            let at = rng.below(items.len());
            if descend {
                return mutate(&mut items[at], rng);
            }
            match rng.below(3) {
                0 => items[at] = bad_value(rng),
                1 => {
                    let copy = items[at].clone();
                    let extra = *rng.pick(&[20, 30, 50, 200]);
                    items.extend(std::iter::repeat_n(copy, extra));
                }
                _ => items.push(bad_value(rng)),
            }
        }
        _ => *value = bad_value(rng),
    }
}

/// What to put at snapshot.json.
enum Plant {
    File(Vec<u8>),
    Missing,
    Directory,
    Fifo,
    Dangling,
    Loop,
    /// Link to a file inside (true) or outside the snapshot directory.
    Link(Vec<u8>, bool),
    Unreadable,
}

/// The plant and, when the contract decides alone, the code it must give.
fn generate(rng: &mut Rng) -> (Plant, Option<&'static str>) {
    let mut doc = document(rng);
    let gap = *rng.pick(&["", " ", "\n  ", "\r\n\t"]);
    let render = |doc: &J| {
        let mut out = String::new();
        write(doc, gap, &mut out);
        out.into_bytes()
    };
    let good = render(&doc);
    match rng.below(20) {
        0..=1 => (Plant::File(good), None),
        2..=9 => {
            for _ in 0..1 + rng.below(3) {
                mutate(&mut doc, rng);
            }
            (Plant::File(render(&doc)), None)
        }
        10..=12 => {
            let mut bytes = good;
            for _ in 0..1 + rng.below(3) {
                if bytes.is_empty() {
                    break;
                }
                let at = rng.below(bytes.len());
                match rng.below(5) {
                    0 => bytes.truncate(at.max(1)),
                    1 => bytes[at] = rng.next() as u8,
                    2 => bytes.insert(at, *rng.pick(b"{}[]\",:\\ \0\x0b\x0c")),
                    3 => {
                        bytes.remove(at);
                    }
                    _ => bytes.extend_from_slice(rng.pick(&[
                        &b"x"[..],
                        b"{}",
                        b",",
                        b"\n\n",
                        b"\xc2\xa0",
                        b"\0",
                    ])),
                }
            }
            (Plant::File(bytes), None)
        }
        13 => {
            let mut bytes = rng
                .pick(&[
                    &b"\xef\xbb\xbf"[..],
                    b"\xff\xfe",
                    b"\xfe\xff",
                    b"\x80",
                    b" \xef\xbb\xbf",
                ])
                .to_vec();
            if rng.chance(50) {
                bytes.extend_from_slice(&good);
            } else {
                // UTF-16, which Python's json.loads would accept from bytes.
                let text = String::from_utf8(good).unwrap();
                bytes = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            }
            (Plant::File(bytes), Some("SNAPSHOT_INVALID_JSON"))
        }
        14 => {
            // Deeper than the parser's limit of 128.
            let depth = *rng.pick(&[130, 500, 1000, 100_000]);
            let (open, close) = *rng.pick(&[("[", "]"), ("{\"a\":", "}")]);
            let text = format!("{}1{}", open.repeat(depth), close.repeat(depth));
            (
                Plant::File(text.into_bytes()),
                Some("SNAPSHOT_INVALID_JSON"),
            )
        }
        15 => {
            let depth = 1 + rng.below(126);
            (
                Plant::File(format!("{}{}", "[".repeat(depth), "]".repeat(depth)).into_bytes()),
                None,
            )
        }
        16 => {
            let size = *rng.pick(&[MAX, MAX + 1, MAX + 4096]);
            let mut bytes = good;
            bytes.resize(size, b' ');
            (
                Plant::File(bytes),
                (size > MAX).then_some("SNAPSHOT_TOO_LARGE"),
            )
        }
        17 => (Plant::Link(good, rng.chance(40)), None),
        _ => (
            match rng.below(7) {
                0 => Plant::Missing,
                1 => Plant::Directory,
                2 => Plant::Fifo,
                3 => Plant::Dangling,
                4 => Plant::Loop,
                5 => Plant::Unreadable,
                _ => Plant::File(Vec::new()),
            },
            None,
        ),
    }
}

fn plant(dir: &Path, what: &Plant) {
    let path = dir.join("snapshot.json");
    std::fs::create_dir_all(dir).unwrap();
    match what {
        Plant::File(bytes) => std::fs::write(&path, bytes).unwrap(),
        Plant::Missing => {}
        Plant::Directory => std::fs::create_dir(&path).unwrap(),
        Plant::Fifo => assert!(run(Command::new("mkfifo").arg(&path), b"").status.success()),
        Plant::Dangling => symlink("gone.json", &path).unwrap(),
        Plant::Loop => symlink("snapshot.json", &path).unwrap(),
        Plant::Link(bytes, inside) => {
            // Relative targets, so they keep their meaning when the directory is renamed.
            let target = if *inside {
                "real.json".to_string()
            } else {
                format!(
                    "../../outside-{}.json",
                    dir.file_name().unwrap().to_string_lossy()
                )
            };
            std::fs::write(dir.join(&target), bytes).unwrap();
            symlink(target, &path).unwrap();
        }
        Plant::Unreadable => {
            std::fs::write(&path, b"{}").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o0)).unwrap();
        }
    }
}

fn get(port: u16, path: &str) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let end = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("no response head");
    let status = std::str::from_utf8(&answer[9..12])
        .unwrap()
        .parse()
        .unwrap();
    (status, answer[end + 4..].to_vec())
}

/// stdin: directory, status, body hex, health body hex, forced code or "-".
const COMPARE: &str = r#"
import json, sys
from pathlib import Path
sys.path.insert(0, 'dashboard')
import serve_readonly
for line in sys.stdin:
    folder, status, body, health, forced = line.rstrip('\n').split('\t')
    try:
        if forced != '-':
            want_status, want = serve_readonly.degraded(forced, None)
        else:
            want_status, want = serve_readonly.read_snapshot(Path(folder) / 'snapshot.json')
        want_code = None if want_status == 200 else want['error']['code']
        got = json.loads(bytes.fromhex(body).decode())
        seen = json.loads(bytes.fromhex(health).decode())
        code = None if int(status) == 200 else got['error']['code']
        assert (int(status), code) == (want_status, want_code), f'got {status} {code}, want {want_status} {want_code}'
        if want_status == 200:
            assert got == want, 'document differs'
        else:
            assert set(got) == {'status', 'error'} and set(got['error']) == {'code', 'message'}, got
            if code == 'SNAPSHOT_INVALID_SCHEMA':
                assert got['error']['message'] == want['error']['message'], f"message {got['error']['message']!r}, want {want['error']['message']!r}"
            assert folder.rsplit('/', 2)[0] not in got['error']['message'], 'path in message'
        assert seen == {'status': 'degraded' if want_code else 'ok', 'snapshot_error': want_code}, f'health {seen}'
        print('ok', want_code or 'OK')
    except Exception as err:
        print('bad', str(err).replace('\n', ' ') or type(err).__name__)
"#;

#[test]
fn served_snapshots_match_the_python_reader() {
    let count = cases(1200);
    let scratch = Scratch::new("snapshot");
    let parked = scratch.path().join("cases");
    // A sibling of the case directories, so relative links resolve the same way after the rename.
    let live = parked.join("live");
    std::fs::create_dir_all(&parked).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_conjection"))
        .args(["ui", "--port", "0", "--snapshot"])
        .arg(live.join("snapshot.json"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port: u16 = line
        .trim_end()
        .trim_end_matches('/')
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap_or_else(|_| panic!("start line {line:?}"));

    let mut wire = String::new();
    for case in 0..count {
        let (what, forced) = generate(&mut Rng::new(SEED, case as u64));
        let folder = parked.join(case.to_string());
        plant(&folder, &what);
        std::fs::rename(&folder, &live).unwrap();
        let (status, body) = get(port, "/api/snapshot");
        let (health_status, health) = get(port, "/api/health");
        std::fs::rename(&live, &folder).unwrap();
        assert_eq!(health_status, 200, "seed {SEED:#x} case {case}");
        wire += &format!(
            "{}\t{status}\t{}\t{}\t{}\n",
            folder.display(),
            hex(&body),
            hex(&health),
            forced.unwrap_or("-")
        );
    }
    let _ = child.kill();
    let _ = child.wait();

    let answer = python(COMPARE, &[], wire.as_bytes());
    assert_eq!(answer.lines().count(), count);
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut bad = Vec::new();
    for (case, line) in answer.lines().enumerate() {
        match line.split_once(' ').unwrap() {
            ("ok", code) => *seen.entry(code).or_default() += 1,
            (_, why) => bad.push((case, why)),
        }
    }
    // One line per kind of difference, with its first case.
    let mut kinds: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (case, why) in &bad {
        kinds.entry(why).or_insert((*case, 0)).1 += 1;
    }
    // Print one document per kind as a reproducer.
    for (case, _) in kinds.values() {
        if let Ok(doc) = std::fs::read(parked.join(case.to_string()).join("snapshot.json")) {
            eprintln!(
                "case {case} document: {}",
                String::from_utf8_lossy(&doc[..doc.len().min(2500)])
            );
        }
    }
    assert!(
        bad.is_empty(),
        "seed {SEED:#x}: {} of {count} differ:\n{}",
        bad.len(),
        kinds
            .iter()
            .map(|(why, (case, n))| format!("{n}x, first case {case}: {why}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    for code in [
        "OK",
        "SNAPSHOT_MISSING",
        "SNAPSHOT_UNREADABLE",
        "SNAPSHOT_TOO_LARGE",
        "SNAPSHOT_INVALID_JSON",
        "SNAPSHOT_INVALID_SCHEMA",
    ] {
        assert!(seen.contains_key(code), "{code} never happened: {seen:?}");
    }
    println!("snapshot: {count} cases {seen:?}");
}
