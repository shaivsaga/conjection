//! `conjection ui` over raw TCP, against an oracle written from the contract.
#![forbid(unsafe_code)]

mod common;

use common::{cases, python, repo, Rng};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SEED: u64 = 0x477;
const LIMIT: usize = 16 * 1024;

struct Server {
    child: Child,
    port: u16,
}

impl Server {
    fn demo() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_conjection"))
            .args(["ui", "--demo", "--port", "0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line
            .trim_end()
            .strip_prefix("cockpit: http://127.0.0.1:")
            .and_then(|rest| rest.strip_suffix('/'))
            .and_then(|p| p.parse().ok())
            .unwrap_or_else(|| panic!("start line: {line:?}"));
        Server { child, port }
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        stream
    }

    /// Send, half close, read to the end. A reset ends the answer like a close does.
    fn ask(&self, request: &[u8]) -> Vec<u8> {
        let mut stream = self.connect();
        let _ = stream.write_all(request);
        let _ = stream.shutdown(Shutdown::Write);
        let mut answer = Vec::new();
        if let Err(err) = stream.read_to_end(&mut answer) {
            assert!(
                !matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ),
                "no close within 8 s for {:?}",
                String::from_utf8_lossy(&request[..request.len().min(200)])
            );
        }
        answer
    }

    fn assert_healthy(&self, context: &str) {
        let request = format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            self.port
        );
        let answer = self.ask(request.as_bytes());
        let response = parse(&answer).unwrap_or_else(|| panic!("{context}: no health answer"));
        assert_eq!(response.status, 200, "{context}");
        let body = String::from_utf8(response.body).unwrap().replace(' ', "");
        assert_eq!(
            body, r#"{"status":"ok","snapshot_error":null}"#,
            "{context}"
        );
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Response {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn parse(answer: &[u8]) -> Option<Response> {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&answer[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next()?;
    assert!(status_line.starts_with("HTTP/1."), "{status_line:?}");
    let status = status_line.split(' ').nth(1)?.parse().ok()?;
    let mut headers = BTreeMap::new();
    for line in lines {
        let (name, value) = line
            .split_once(": ")
            .expect("response header without colon");
        assert!(
            headers
                .insert(name.to_string(), value.to_string())
                .is_none(),
            "header {name} twice"
        );
    }
    Some(Response {
        status,
        headers,
        body: answer[end + 4..].to_vec(),
    })
}

const PATHS: &[(&str, &str, &str)] = &[
    ("/", "index.html", "text/html; charset=utf-8"),
    ("/index.html", "index.html", "text/html; charset=utf-8"),
    ("/styles.css", "styles.css", "text/css; charset=utf-8"),
    ("/app.js", "app.js", "text/javascript; charset=utf-8"),
    ("/tokens.json", "tokens.json", "application/json"),
    ("/favicon.svg", "favicon.svg", "image/svg+xml"),
    ("/api/snapshot", "", "application/json"),
    ("/api/health", "", "application/json"),
];

const BAD_PATHS: &[&str] = &[
    "/../lean-aci/contracts.py",
    "/%2e%2e/lean-aci/contracts.py",
    "/..%2f..%2fetc/passwd",
    "//etc/passwd",
    "/etc/passwd",
    "/serve_readonly.py",
    "/fixtures/sample_snapshot.json",
    "/schema/cockpit_snapshot.v1.schema.json",
    "/./app.js",
    "//app.js",
    "/app.js/",
    "/APP.JS",
    "/app.js%00",
    "/%61pp.js",
    "/api/health/",
    "/api//health",
    "/api/%68ealth",
    "/api",
    "/index.html#x",
    "/.git/config",
    "/x/../app.js",
    "/app.js;x",
    "/\\app.js",
    "/é",
];

/// One request with the statuses the contract allows for it. `None` in the list: closing without
/// an answer is fine.
struct Case {
    bytes: Vec<u8>,
    allowed: Vec<Option<u16>>,
    head: bool,
    path: String,
}

fn generate(rng: &mut Rng, port: u16) -> Case {
    let good_hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let method = if rng.chance(75) {
        *rng.pick(&["GET", "GET", "HEAD"])
    } else {
        *rng.pick(&[
            "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "TRACE", "CONNECT", "get", "Head",
            "MADEUP", "GETX",
        ])
    };
    let mut path = if rng.chance(60) {
        rng.pick(PATHS).0.to_string()
    } else {
        rng.pick(BAD_PATHS).to_string()
    };
    if rng.chance(15) {
        path += rng.pick(&["?", "?x=1", "?../..", "?%2f", "??", "?host=a"]);
    }
    let mut target = path.clone();
    let mut version = "HTTP/1.1".to_string();
    let mut spaces = [" ".to_string(), " ".to_string()];
    let mut hosts: Vec<(String, String)> = vec![("Host".into(), rng.pick(&good_hosts).clone())];
    let mut extra: Vec<String> = Vec::new();
    let mut eol = "\r\n";
    let mut malformed = false;
    let mut ambiguous = false;
    let mut oversize = false;
    let mut near_limit = false;

    if rng.chance(40) {
        let h = rng.pick(&good_hosts).clone();
        match rng.below(16) {
            0 => hosts.clear(),
            1 => hosts.push(("Host".into(), h)),
            2 => hosts.push(("host".into(), "example.org".into())),
            3 => hosts[0].1 = format!("127.0.0.1:{}", port.wrapping_add(1)),
            4 => {
                hosts[0].1 = rng
                    .pick(&["127.0.0.1", "localhost", "127.0.0.1:80", "localhost:", ""])
                    .to_string()
            }
            5 => hosts[0].1 = format!("{h}.example.org"),
            6 => hosts[0].1 = format!("evil-{h}"),
            7 => hosts[0].1 = format!("evil.{h}"),
            8 => {
                hosts[0].1 = h
                    .replace("localhost", "LOCALHOST")
                    .replace("127.0.0.1", "LocalHost")
            }
            9 => hosts[0].1 = h.replace(':', ".:"),
            10 => hosts[0].1 = format!("user{}{h}", '@'),
            11 => hosts[0].1 = format!("{h} {h}"),
            12 => hosts[0].1 = format!("{h}0"),
            13 => hosts[0].1 = h.replace(':', ":0"),
            14 => {
                hosts[0].1 = format!(
                    "{}:{port}",
                    rng.pick(&[
                        concat!("[::", "1]"),
                        "127.1",
                        "2130706433",
                        concat!("0.0", ".0.0")
                    ])
                )
            }
            _ => hosts[0].0 = rng.pick(&["host", "HOST", "hOsT"]).to_string(),
        }
    }
    if rng.chance(10) {
        // Absolute and other forms of the target.
        target = match rng.below(4) {
            0 => format!("http://127.0.0.1:{port}{path}"),
            1 => format!("localhost:{port}{path}"),
            2 => "*".to_string(),
            _ => path.trim_start_matches('/').to_string() + "x",
        };
        malformed = true;
    }
    if rng.chance(20) {
        match rng.below(12) {
            0 => {
                version = rng
                    .pick(&[
                        "HTTP/1",
                        "HTTP/11",
                        "HTP/1.1",
                        "http/1.1",
                        "HTTP/1.1.1",
                        "HTTP/a.b",
                        "1.1",
                        "HTTP/",
                    ])
                    .to_string();
                malformed = true;
            }
            1 => version = rng.pick(&["HTTP/1.0", "HTTP/1.1"]).to_string(),
            2 => {
                version = rng
                    .pick(&["HTTP/2.0", "HTTP/1.2", "HTTP/0.9", "HTTP/9.9"])
                    .to_string();
                ambiguous = true;
            }
            3 => {
                // Not three tokens.
                match rng.below(4) {
                    0 => version.clear(),
                    1 => version += " x",
                    2 => target += " x",
                    _ => {
                        version.clear();
                        spaces[1].clear();
                    }
                }
                malformed = true;
            }
            4 => {
                spaces[rng.below(2)] = rng.pick(&["  ", "\t", " \t"]).to_string();
                malformed = true;
            }
            5 => {
                extra.push(rng.pick(&["NoColon", "Host", "x y"]).to_string());
                malformed = true;
            }
            6 => {
                extra.push(rng.pick(&["X-A : 1", "X-A\t: 1", "Host : a"]).to_string());
                malformed = true;
            }
            7 => {
                extra.push(format!(
                    "X-A: a{}b",
                    rng.pick(&["\0", "\u{1}", "\u{b}", "\u{1f}", "\u{7f}", "\r", "\u{c}"])
                ));
                malformed = true;
            }
            8 => {
                target += rng.pick(&["\0", "\u{1}", "\r", "\u{7f}", "\u{1b}"]);
                malformed = true;
            }
            9 => {
                eol = "\n";
                ambiguous = true;
            }
            10 => {
                extra.push(
                    rng.pick(&[
                        "X-A:\t1",
                        "X-A: é",
                        "X-A:",
                        "X-A:1",
                        " folded",
                        "X-A: a\tb",
                        ": x",
                    ])
                    .to_string(),
                );
                ambiguous = true;
            }
            _ => {
                let pad = *rng.pick(&[" ", "\t", "  "]);
                if let Some(host) = hosts.first_mut() {
                    host.1 = if rng.chance(50) {
                        format!("{}{pad}", host.1)
                    } else {
                        format!("{pad}{}", host.1)
                    };
                }
                ambiguous = true;
            }
        }
    }
    if rng.chance(6) {
        // Head sizes around and far beyond the limit.
        oversize = true;
        near_limit = rng.chance(60);
    }

    let mut lines = vec![format!(
        "{method}{}{target}{}{version}",
        spaces[0], spaces[1]
    )];
    lines.extend(hosts.iter().map(|(n, v)| format!("{n}: {v}")));
    lines.extend(extra);
    let mut text = lines.join(eol) + eol;
    let mut size = 0;
    if oversize {
        let without = text.len() + "X-Pad: ".len() + 2 * eol.len();
        size = if near_limit {
            LIMIT - 40 + rng.below(80)
        } else {
            LIMIT + 1000 + rng.below(20_000)
        };
        text += &format!("X-Pad: {}{eol}", "a".repeat(size - without));
    }
    text += eol;

    let host_ok = hosts.len() == 1
        && hosts[0].0.eq_ignore_ascii_case("host")
        && good_hosts.contains(&hosts[0].1);
    let bare = path.split('?').next().unwrap();
    let known = PATHS.iter().any(|p| p.0 == bare);
    let get = method == "GET" || method == "HEAD";
    let status = if malformed {
        400
    } else if !get {
        405
    } else if !host_ok {
        403
    } else if !known {
        404
    } else {
        200
    };
    let mut allowed = vec![Some(status)];
    if ambiguous {
        // Either strict (400, or 403 for a padded Host) or lenient is defensible.
        allowed.extend([Some(400), Some(403)]);
        if hosts.len() == 1 && good_hosts.contains(&hosts[0].1.trim().to_string()) {
            allowed.push(Some(if !get {
                405
            } else if !known {
                404
            } else {
                200
            }));
        }
        // With bare LF the head never ends, so a server may also just close.
        if eol == "\n" {
            allowed.push(None);
        }
    }
    let mut case = Case {
        bytes: text.into_bytes(),
        allowed,
        head: method == "HEAD",
        path: bare.to_string(),
    };
    if oversize {
        if size > LIMIT + 4 {
            case.allowed = vec![Some(431)];
        } else if size + 4 > LIMIT {
            case.allowed.push(Some(431));
        }
    }

    // Truncation and raw garbage replace the case above.
    match rng.below(20) {
        0 => {
            let keep = rng.below(case.bytes.len().saturating_sub(4).max(1));
            case.bytes.truncate(keep);
            case.allowed = vec![None, Some(400)];
            if keep > LIMIT {
                case.allowed.push(Some(431));
            }
            case.head = false;
        }
        1 => {
            case.bytes = rng.bytes(600);
            if rng.chance(50) {
                case.bytes.extend_from_slice(b"\r\n\r\n");
            }
            case.allowed = vec![None, Some(400)];
            case.head = false;
        }
        2 => {
            // A body is never read, so it changes nothing.
            if !oversize && eol == "\r\n" {
                case.bytes.extend_from_slice(b"GET /x HTTP/1.1\r\n\r\n");
            }
        }
        _ => {}
    }
    case
}

#[test]
fn every_answer_is_the_one_the_contract_predicts() {
    let count = cases(1500);
    let headers: Vec<(String, String)> = python(
        "import sys\nsys.path.insert(0, 'dashboard')\nimport serve_readonly\nfor n, v in serve_readonly.HEADERS.items(): print(n + '\\t' + v)",
        &[],
        b"",
    )
    .lines()
    .map(|l| l.split_once('\t').map(|(n, v)| (n.to_string(), v.to_string())).unwrap())
    .collect();
    assert_eq!(headers.len(), 4);
    let dashboard = repo().join("dashboard");
    let asset = |name: &str| std::fs::read(dashboard.join(name)).unwrap();
    let secrets: Vec<String> = [
        std::env::var("HOME").ok(),
        Some(repo().display().to_string()),
        Some(std::env::temp_dir().display().to_string()),
    ]
    .into_iter()
    .flatten()
    .filter(|s| s.len() > 3)
    .collect();

    let server = Server::demo();
    let mut failures = Vec::new();
    let mut seen: BTreeMap<u16, usize> = BTreeMap::new();
    for number in 0..count {
        let rng = &mut Rng::new(SEED, number as u64);
        let case = generate(rng, server.port);
        let answer = server.ask(&case.bytes);
        let show = || {
            format!(
                "seed {SEED:#x} case {number}: {:?}",
                String::from_utf8_lossy(&case.bytes[..case.bytes.len().min(300)])
            )
        };
        let response = parse(&answer);
        let status = response.as_ref().map(|r| r.status);
        if !case.allowed.contains(&status) {
            failures.push(format!(
                "{}: got {status:?}, allowed {:?} ({} request bytes)",
                show(),
                case.allowed,
                case.bytes.len()
            ));
        }
        if let Some(r) = response {
            *seen.entry(r.status).or_default() += 1;
            assert!(
                [200, 400, 403, 404, 405, 431, 503].contains(&r.status),
                "{}: status {}",
                show(),
                r.status
            );
            for (name, value) in &headers {
                assert_eq!(r.headers.get(name), Some(value), "{}: {name}", show());
            }
            assert_eq!(
                r.headers.get("Connection").map(String::as_str),
                Some("close"),
                "{}",
                show()
            );
            assert!(r.headers.contains_key("Content-Type"), "{}", show());
            let length: usize = r.headers["Content-Length"].parse().unwrap();
            if r.status == 405 {
                assert_eq!(r.headers["Allow"], "GET, HEAD", "{}", show());
            }
            // A refused head may have no readable method, so there HEAD may get the body or not.
            if case.head && (r.body.is_empty() || (r.status != 400 && r.status != 431)) {
                assert!(r.body.is_empty(), "{}: HEAD with a body", show());
            } else {
                assert_eq!(r.body.len(), length, "{}", show());
            }
            let body = String::from_utf8_lossy(&r.body);
            match PATHS
                .iter()
                .find(|p| p.0 == case.path)
                .filter(|_| r.status == 200)
            {
                Some((_, file, kind)) => {
                    assert_eq!(r.headers["Content-Type"], *kind, "{}", show());
                    if !file.is_empty() {
                        let want = asset(file);
                        assert_eq!(length, want.len(), "{}", show());
                        assert!(
                            case.head || r.body == want,
                            "{}: body differs from {file}",
                            show()
                        );
                    }
                }
                None => {
                    assert!(r.body.len() < 200, "{}: long error body", show());
                    for secret in &secrets {
                        assert!(!body.contains(secret), "{}: body leaks a path", show());
                    }
                }
            }
        }
        if number % 100 == 99 {
            server.assert_healthy(&format!("after case {number} (seed {SEED:#x})"));
        }
    }
    server.assert_healthy("after all cases");
    assert!(
        failures.is_empty(),
        "{} of {count} cases:\n{}",
        failures.len(),
        failures[..failures.len().min(8)].join("\n")
    );
    for status in [200, 400, 403, 404, 405, 431] {
        assert!(
            seen.contains_key(&status),
            "status {status} never seen: {seen:?}"
        );
    }
    println!("http: {count} cases, statuses {seen:?}");
}

#[test]
fn disconnects_and_floods_do_not_end_the_server() {
    let server = Server::demo();
    let count = cases(500);
    for number in 0..count {
        let rng = &mut Rng::new(SEED ^ 1, number as u64);
        let request = generate(rng, server.port).bytes;
        let mut stream = server.connect();
        let _ = stream.write_all(&request[..rng.below(request.len() + 1)]);
        // Some leave at once; some after the answer arrived unread, which resets the connection.
        if rng.chance(10) {
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(stream);
    }
    // Refused at the cap is fine while the old threads drain.
    std::thread::sleep(Duration::from_millis(500));
    server.assert_healthy("after early disconnects");
    println!("http: {count} early disconnects");
}

#[test]
fn a_slow_client_is_cut_off_and_blocks_nobody() {
    let server = Server::demo();
    let started = Instant::now();
    let mut slow = server.connect();
    slow.write_all(b"GET / HTTP/1.1\r\n").unwrap();
    let mut feeder = slow.try_clone().unwrap();
    // One byte a second restarts any per-read timeout, so only a total deadline ends this.
    let feeding = std::thread::spawn(move || {
        while started.elapsed() < Duration::from_secs(9) && feeder.write_all(b"x").is_ok() {
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    let quick = Instant::now();
    server.assert_healthy("beside a slow client");
    assert!(
        quick.elapsed() < Duration::from_secs(1),
        "blocked for {:?}",
        quick.elapsed()
    );
    let mut sink = Vec::new();
    let _ = slow.read_to_end(&mut sink);
    let cut = started.elapsed();
    assert!(
        cut > Duration::from_secs(3) && cut < Duration::from_millis(6500),
        "cut after {cut:?}"
    );
    let _ = slow.shutdown(Shutdown::Both);
    feeding.join().unwrap();
}

#[test]
fn connections_past_the_cap_are_closed_and_the_server_recovers() {
    let server = Server::demo();
    let held: Vec<_> = (0..64).map(|_| server.connect()).collect();
    std::thread::sleep(Duration::from_millis(500));
    let started = Instant::now();
    let answer = server.ask(
        format!(
            "GET /api/health HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
            server.port
        )
        .as_bytes(),
    );
    assert!(answer.is_empty(), "connection 65 was served");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "connection 65 was held, not closed"
    );
    std::thread::sleep(Duration::from_secs(6));
    server.assert_healthy("after 64 idle connections timed out");
    drop(held);
}
