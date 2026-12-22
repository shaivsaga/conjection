//! Read and check a cockpit snapshot, as dashboard/serve_readonly.py does.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::sync::OnceLock;

use crate::json::{self, Value};
use crate::regex::Regex;

/// Largest snapshot that is served.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
// Linux errno of a symlink loop. The matching ErrorKind is not stable in Rust 1.83.
const ELOOP: i32 = 40;
const SCHEMA: &str = include_str!("../dashboard/schema/cockpit_snapshot.v1.schema.json");
const KEYWORDS: [&str; 17] = [
    "$schema",
    "$defs",
    "$ref",
    "title",
    "description",
    "type",
    "enum",
    "format",
    "pattern",
    "minimum",
    "minLength",
    "maxLength",
    "maxItems",
    "items",
    "properties",
    "required",
    "additionalProperties",
];

/// The API's error code and message.
pub type Problem = (&'static str, String);

/// Whether `raw` is a snapshot that may be served.
pub fn check(raw: &[u8]) -> Result<(), Problem> {
    parse_checked(raw).map(|_| ())
}

fn parse_checked(raw: &[u8]) -> Result<Value, Problem> {
    if raw.len() > MAX_BYTES {
        let message = format!("snapshot exceeds {MAX_BYTES} bytes");
        return Err(("SNAPSHOT_TOO_LARGE", message));
    }
    let value = json::parse(raw).map_err(|_| {
        (
            "SNAPSHOT_INVALID_JSON",
            "snapshot is not valid JSON".to_string(),
        )
    })?;
    static PARSED: OnceLock<Value> = OnceLock::new();
    let schema = PARSED.get_or_init(|| json::parse(SCHEMA.as_bytes()).unwrap_or(Value::Null));
    conform(&value, schema, "snapshot", schema).map_err(|m| ("SNAPSHOT_INVALID_SCHEMA", m))?;
    Ok(value)
}

fn degraded(code: &str, message: String) -> (u16, Vec<u8>) {
    let error = Value::obj([("code", code.into()), ("message", message.into())]);
    let body = Value::obj([("status", "degraded".into()), ("error", error)]);
    (503, body.to_string().into_bytes())
}

/// HTTP status and body for snapshot bytes.
pub fn respond(raw: &[u8]) -> (u16, Vec<u8>) {
    match parse_checked(raw) {
        Ok(value) => (200, value.to_string().into_bytes()),
        Err((code, message)) => degraded(code, message),
    }
}

// The text of an I/O error without its errno suffix. It never names a path.
fn reason(err: &io::Error) -> String {
    let text = err.to_string();
    text.split(" (os error")
        .next()
        .unwrap_or("read failed")
        .to_string()
}

/// HTTP status and body for the snapshot file. A bad file yields an error code, never substitute values.
pub fn read(path: &Path) -> (u16, Vec<u8>) {
    let unreadable = |message: String| degraded("SNAPSHOT_UNREADABLE", message);
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(err)
            if err.raw_os_error() == Some(ELOOP)
                || matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
        {
            return degraded("SNAPSHOT_MISSING", "snapshot file does not exist".into())
        }
        Err(err) => return unreadable(reason(&err)),
    };
    // Checked before opening: opening a FIFO would block.
    if !meta.is_file() {
        return unreadable("snapshot is not a regular file".into());
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let inside = fs::canonicalize(path)
        .and_then(|real| Ok(real.starts_with(fs::canonicalize(parent.unwrap_or(Path::new(".")))?)));
    match inside {
        Ok(true) => {}
        Ok(false) => return unreadable("snapshot link leaves its directory".into()),
        Err(err) => return unreadable(reason(&err)),
    }
    let mut raw = Vec::new();
    let read = File::open(path).and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut raw));
    match read {
        Ok(_) => respond(&raw),
        Err(err) => unreadable(reason(&err)),
    }
}

fn is_integer(written: &str) -> bool {
    !written.contains(['.', 'e', 'E'])
}

fn is_type(value: &Value, kind: &str) -> bool {
    match (kind, value) {
        ("object", Value::Obj(_)) | ("array", Value::Arr(_)) => true,
        ("string", Value::Str(_)) | ("null", Value::Null) => true,
        ("integer", Value::Num(n)) => is_integer(n),
        ("number", Value::Num(n)) => is_integer(n) || n.parse::<f64>().is_ok_and(f64::is_finite),
        _ => false,
    }
}

// The schema's format, after its pattern: a real calendar time such as 2026-01-31T23:59:59Z.
fn is_utc_time(text: &str) -> bool {
    let shape = b"0000-00-00T00:00:00Z";
    let bytes = text.as_bytes();
    if bytes.len() != shape.len()
        || !bytes.iter().zip(shape).all(|(b, s)| match s {
            b'0' => b.is_ascii_digit(),
            _ => b == s,
        })
    {
        return false;
    }
    let number = |from: usize, to: usize| {
        text.get(from..to)
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(u32::MAX)
    };
    let (year, month) = (number(0, 4), number(5, 7));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => return false,
    };
    year >= 1
        && (1..=days).contains(&number(8, 10))
        && number(11, 13) < 24
        && number(14, 16) < 60
        && number(17, 19) < 60
}

// Mirrors `conform` in lean-aci/contracts.py, messages included. The parser bounds the depth.
fn conform(value: &Value, schema: &Value, label: &str, root: &Value) -> Result<(), String> {
    let fail = |what: &str| Err(format!("{label}: {what}"));
    let supported =
        |keys: &[(String, Value)]| keys.iter().all(|(key, _)| KEYWORDS.contains(&key.as_str()));
    if !matches!(schema, Value::Obj(keys) if supported(keys)) {
        return fail("schema uses an unsupported keyword");
    }
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/$defs/").unwrap_or(reference);
        let target = root.get("$defs").and_then(|d| d.get(name));
        return conform(value, target.unwrap_or(&Value::Null), label, root);
    }
    let kinds: Vec<&str> = match schema.get("type") {
        Some(Value::Arr(kinds)) => kinds.iter().filter_map(Value::as_str).collect(),
        Some(kind) => kind.as_str().into_iter().collect(),
        None => Vec::new(),
    };
    if !kinds.iter().any(|kind| is_type(value, kind)) {
        return fail(&format!("expected {}", kinds.join(" or ")));
    }
    if let Some(Value::Arr(allowed)) = schema.get("enum") {
        if !allowed.contains(value) {
            return fail("value is not allowed");
        }
    }
    let number = |key: &str| match schema.get(key) {
        Some(Value::Num(n)) => n.parse::<f64>().ok(),
        _ => None,
    };
    let longer = |key: &str, len: usize| number(key).is_some_and(|max| len as f64 > max);
    match value {
        Value::Str(text) => {
            let length = text.chars().count();
            if number("minLength").is_some_and(|min| (length as f64) < min)
                || longer("maxLength", length)
            {
                return fail("bad length");
            }
            if let Some(pattern) = schema.get("pattern").and_then(Value::as_str) {
                // Matched in full, so a trailing newline cannot slip past `$`.
                let full = Regex::new(pattern, 0)
                    .ok()
                    .and_then(|r| r.full_captures(text).ok().flatten());
                if full.is_none() {
                    return fail("bad format");
                }
            }
            if schema.get("format").and_then(Value::as_str) == Some("date-time")
                && !is_utc_time(text)
            {
                return fail("not a date");
            }
        }
        Value::Arr(items) => {
            if longer("maxItems", items.len()) {
                return fail("too many items");
            }
            let each = schema.get("items").unwrap_or(&Value::Null);
            for (index, item) in items.iter().enumerate() {
                conform(item, each, &format!("{label}[{index}]"), root)?;
            }
        }
        Value::Obj(members) => {
            let fields = schema.get("properties");
            if let Some(Value::Arr(required)) = schema.get("required") {
                for key in required.iter().filter_map(Value::as_str) {
                    if value.get(key).is_none() {
                        return fail(&format!("missing {key}"));
                    }
                }
            }
            if members
                .iter()
                .any(|(k, _)| fields.and_then(|f| f.get(k)).is_none())
            {
                return fail("unknown field");
            }
            for (key, item) in members {
                if let Some(field) = fields.and_then(|f| f.get(key)) {
                    conform(item, field, &format!("{label}.{key}"), root)?;
                }
            }
        }
        Value::Num(n) => {
            if let (Some(min), Ok(n)) = (number("minimum"), n.parse::<f64>()) {
                if n < min {
                    return fail("below minimum");
                }
            }
        }
        Value::Null | Value::Bool(_) => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../dashboard/fixtures/sample_snapshot.json");

    #[test]
    fn fixture_passes_and_damage_is_named() {
        assert_eq!(check(FIXTURE.as_bytes()), Ok(()));
        assert_eq!(check(b"{").unwrap_err().0, "SNAPSHOT_INVALID_JSON");
        assert_eq!(
            check(b"{}").unwrap_err(),
            ("SNAPSHOT_INVALID_SCHEMA", "snapshot: missing meta".into())
        );
        assert_eq!(
            check(&vec![b' '; MAX_BYTES + 1]).unwrap_err().0,
            "SNAPSHOT_TOO_LARGE"
        );
    }

    #[test]
    fn calendar_times() {
        assert!(is_utc_time("2028-02-29T23:59:59Z"));
        for bad in [
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "0000-01-01T00:00:00Z",
            "2026-01-01T00:00:60Z",
        ] {
            assert!(!is_utc_time(bad), "{bad}");
        }
    }
}
