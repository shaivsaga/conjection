//! Read-only cockpit server: GET and HEAD on loopback, assets embedded in the binary.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::json::{self, Value};
use crate::snapshot;

const MAX_CONNECTIONS: usize = 64;
const MAX_HEAD: usize = 16 * 1024;
const DEADLINE: Duration = Duration::from_secs(5);

const HEADERS: [(&str, &str); 4] = [
    (
        "Content-Security-Policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
         connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    ),
    ("X-Content-Type-Options", "nosniff"),
    ("Referrer-Policy", "no-referrer"),
    ("Cache-Control", "no-store"),
];

const FIXTURE: &[u8] = include_bytes!("../dashboard/fixtures/sample_snapshot.json");

fn asset(path: &str) -> Option<(&'static [u8], &'static str)> {
    const HTML: &str = "text/html; charset=utf-8";
    Some(match path {
        "/" | "/index.html" => (include_bytes!("../dashboard/index.html"), HTML),
        "/styles.css" => (
            include_bytes!("../dashboard/styles.css"),
            "text/css; charset=utf-8",
        ),
        "/app.js" => (
            include_bytes!("../dashboard/app.js"),
            "text/javascript; charset=utf-8",
        ),
        "/tokens.json" => (
            include_bytes!("../dashboard/tokens.json"),
            "application/json",
        ),
        "/favicon.svg" => (include_bytes!("../dashboard/favicon.svg"), "image/svg+xml"),
        _ => return None,
    })
}

/// Where `/api/snapshot` gets its document.
pub enum Source {
    Demo,
    File(PathBuf),
}

impl Source {
    fn read(&self) -> (u16, Vec<u8>) {
        match self {
            Source::Demo => snapshot::respond(FIXTURE),
            Source::File(path) => snapshot::read(path),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub method: String,
    pub target: String,
    /// Every `Host` header value.
    pub hosts: Vec<String>,
}

/// Parses a request head through its blank line. `Err` is the status to answer with.
pub fn parse_head(raw: &[u8]) -> Result<Head, u16> {
    let mut lines =
        raw.split_inclusive(|&b| b == b'\n')
            .map(|line| match line.strip_suffix(b"\n") {
                Some(line) => Ok(line.strip_suffix(b"\r").unwrap_or(line)),
                None => Err(400u16),
            });
    let control = |line: &[u8], tab: bool| {
        line.iter()
            .any(|&b| (b < 0x20 && !(tab && b == b'\t')) || b == 0x7f)
    };
    let first = lines.next().ok_or(400u16)??;
    if control(first, false) {
        return Err(400);
    }
    let tokens: Vec<&[u8]> = first.split(|&b| b == b' ').collect();
    let [method, target, version] = tokens[..] else {
        return Err(400);
    };
    if method.is_empty()
        || !target.starts_with(b"/")
        || !matches!(version, b"HTTP/1.0" | b"HTTP/1.1")
    {
        return Err(400);
    }
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let mut hosts = Vec::new();
    loop {
        let line = lines.next().ok_or(400u16)??;
        if line.is_empty() {
            break;
        }
        let colon = line.iter().position(|&b| b == b':').ok_or(400u16)?;
        let name = line.get(..colon).unwrap_or_default();
        if control(line, true) || name.is_empty() || name.iter().any(|b| b" \t".contains(b)) {
            return Err(400);
        }
        if name.eq_ignore_ascii_case(b"host") {
            let value = text(line.get(colon + 1..).unwrap_or_default());
            hosts.push(value.trim_matches([' ', '\t']).to_string());
        }
    }
    Ok(Head {
        method: text(method),
        target: text(target),
        hosts,
    })
}

struct Reply {
    status: u16,
    kind: &'static str,
    body: Vec<u8>,
}

fn reply(status: u16, body: Vec<u8>) -> Reply {
    Reply {
        status,
        kind: "application/json",
        body,
    }
}

fn error(status: u16, message: &str) -> Reply {
    let body = Value::obj([("error", message.into())]);
    reply(status, body.to_string().into_bytes())
}

fn health(source: &Source) -> Reply {
    let (status, body) = source.read();
    let code = (status != 200)
        .then(|| json::parse(&body).ok())
        .flatten()
        .and_then(|v| Some(v.get("error")?.get("code")?.clone()));
    let word = if status == 200 { "ok" } else { "degraded" };
    let body = Value::obj([
        ("status", word.into()),
        ("snapshot_error", code.unwrap_or(Value::Null)),
    ]);
    reply(200, body.to_string().into_bytes())
}

fn route(head: &Head, port: u16, source: &Source) -> Reply {
    if head.method != "GET" && head.method != "HEAD" {
        return error(405, "read-only server");
    }
    // A foreign Host header means a web page rebound its own name to loopback.
    let ours = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !matches!(&head.hosts[..], [host] if ours.contains(host)) {
        return error(403, "unexpected Host header");
    }
    match head.target.split('?').next().unwrap_or_default() {
        "/api/snapshot" => {
            let (status, body) = source.read();
            reply(status, body)
        }
        "/api/health" => health(source),
        path => match asset(path) {
            Some((body, kind)) => Reply {
                status: 200,
                kind,
                body: body.to_vec(),
            },
            None => error(404, "not found"),
        },
    }
}

fn render(reply: &Reply, head_only: bool) -> Vec<u8> {
    let reason = match reply.status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        431 => "Request Header Fields Too Large",
        _ => "Service Unavailable",
    };
    let mut out = format!("HTTP/1.1 {} {reason}\r\n", reply.status);
    for (name, value) in HEADERS {
        out += &format!("{name}: {value}\r\n");
    }
    if reply.status == 405 {
        out += "Allow: GET, HEAD\r\n";
    }
    out += &format!(
        "Content-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.kind,
        reply.body.len()
    );
    let mut out = out.into_bytes();
    if !head_only {
        out.extend_from_slice(&reply.body);
    }
    out
}

/// Length of the head, blank line included, once it has arrived.
fn head_end(buffer: &[u8]) -> Option<usize> {
    buffer.iter().enumerate().find_map(|(i, &b)| {
        let rest = buffer.get(i + 1..).filter(|_| b == b'\n')?;
        if rest.starts_with(b"\n") {
            Some(i + 2)
        } else {
            rest.starts_with(b"\r\n").then_some(i + 3)
        }
    })
}

// Time left before `end`. An error once it has passed: a zero socket timeout is invalid.
fn left(end: Instant) -> io::Result<Duration> {
    let left = end.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(left)
}

fn handle(mut stream: TcpStream, port: u16, source: &Source) -> io::Result<()> {
    // One deadline for the whole exchange, so a slow client cannot restart it.
    let end = Instant::now() + DEADLINE;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    let length = loop {
        if let Some(length) = head_end(&buffer) {
            break Some(length);
        }
        if buffer.len() >= MAX_HEAD {
            break None;
        }
        stream.set_read_timeout(Some(left(end)?))?;
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(chunk.get(..n).unwrap_or_default());
    };
    let (answer, head_only) = match length.filter(|&n| n <= MAX_HEAD) {
        None => (error(431, "request head too large"), false),
        Some(n) => match parse_head(buffer.get(..n).unwrap_or_default()) {
            Ok(head) => (route(&head, port, source), head.method == "HEAD"),
            Err(status) => (error(status, "bad request"), buffer.starts_with(b"HEAD ")),
        },
    };
    let out = render(&answer, head_only);
    let mut rest = &out[..];
    while !rest.is_empty() {
        stream.set_write_timeout(Some(left(end)?))?;
        let n = stream.write(rest)?;
        if n == 0 {
            return Ok(());
        }
        rest = rest.get(n..).unwrap_or_default();
    }
    stream.shutdown(Shutdown::Write)?;
    // Closing with unread input resets the connection and can lose the reply, so discard a little.
    let linger = end.min(Instant::now() + Duration::from_millis(200));
    for _ in 0..32 {
        stream.set_read_timeout(Some(left(linger)?))?;
        if stream.read(&mut chunk)? == 0 {
            break;
        }
    }
    Ok(())
}

struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Listens on loopback. Port 0 picks a free port.
pub fn bind(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind(("127.0.0.1", port))
}

/// Serves until the process ends.
pub fn serve(listener: TcpListener, source: Source) {
    let port = listener.local_addr().map_or(0, |a| a.port());
    let source = Arc::new(source);
    let live = Arc::new(AtomicUsize::new(0));
    loop {
        let Ok((stream, _)) = listener.accept() else {
            // Out of descriptors and the like: wait instead of spinning.
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        let taken = live.fetch_add(1, Ordering::SeqCst);
        let slot = Slot(Arc::clone(&live));
        if taken >= MAX_CONNECTIONS {
            continue;
        }
        let source = Arc::clone(&source);
        // A failed spawn drops the closure, which closes the stream and frees the slot.
        let _ = thread::Builder::new().spawn(move || {
            let _slot = slot;
            let _ = handle(stream, port, &source);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads() {
        let ok = parse_head(b"GET /a?b HTTP/1.1\r\nHOST:  h:1 \r\n\r\n").unwrap();
        assert_eq!((ok.method.as_str(), ok.target.as_str()), ("GET", "/a?b"));
        assert_eq!(ok.hosts, ["h:1"]);
        for bad in [
            "",
            "GET /\r\n\r\n",
            "GET / HTTP/1.1",
            "GET / HTTP/1.1\r\n",
            "GET  / HTTP/1.1\r\n\r\n",
            "GET x HTTP/1.1\r\n\r\n",
            "GET / HTTP/2.0\r\n\r\n",
            "GET / HTTP/1.1\r\nHost : a\r\n\r\n",
            "GET / HTTP/1.1\r\nnocolon\r\n\r\n",
            "GET / HTTP/1.1\r\n folded: x\r\n\r\n",
            "GET / HTTP/1.1\r\nA: b\rc\r\n\r\n",
            "GET / HTTP/1.1\r\nA: \u{1}\r\n\r\n",
        ] {
            assert_eq!(parse_head(bad.as_bytes()), Err(400), "{bad:?}");
        }
    }

    #[test]
    fn order_of_refusals() {
        let status = |text: &str| {
            let head = parse_head(text.as_bytes()).unwrap();
            route(&head, 80, &Source::Demo).status
        };
        assert_eq!(status("PUT /nope HTTP/1.1\r\n\r\n"), 405);
        assert_eq!(status("GET /nope HTTP/1.1\r\n\r\n"), 403);
        let ours = "Host: localhost:80\r\n";
        assert_eq!(status(&format!("GET /nope HTTP/1.1\r\n{ours}\r\n")), 404);
        assert_eq!(status(&format!("GET / HTTP/1.1\r\n{ours}{ours}\r\n")), 403);
        assert_eq!(
            status(&format!("GET /api/snapshot?x HTTP/1.1\r\n{ours}\r\n")),
            200
        );
        assert_eq!(status(&format!("GET /%2e HTTP/1.1\r\n{ours}\r\n")), 404);
    }
}
