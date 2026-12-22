use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

pub const USAGE: &str = "Usage: lean-sandbox-verifier CGROUP_PARENT LEAN_ROOT \
[--memory-mib N] [--timeout-ms N] < Submission.lean\n\
Both paths must be absolute. The first line of the input must be 'module'.\n\
Input: UTF-8, at most 1 MiB, no NUL bytes.\n\
Memory: 64..65536 MiB (default 6144). Timeout: 1..600000 ms (default 60000).";

#[derive(Debug)]
pub struct Options {
    pub parent: PathBuf,
    pub lean_root: PathBuf,
    pub memory_bytes: u64,
    pub timeout: Duration,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, USAGE)
}

fn number(value: &OsStr, min: u64, max: u64) -> io::Result<u64> {
    value
        .to_str()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(invalid)
}

pub fn parse(args: &[OsString]) -> io::Result<Options> {
    let [parent, root, flags @ ..] = args else {
        return Err(invalid());
    };
    let parent = PathBuf::from(parent);
    let lean_root = PathBuf::from(root);
    if !parent.is_absolute() || !lean_root.is_absolute() {
        return Err(invalid());
    }
    let mut memory_mib = None;
    let mut timeout_ms = None;
    for pair in flags.chunks(2) {
        let [name, value] = pair else {
            return Err(invalid());
        };
        match name.to_str() {
            Some("--memory-mib") if memory_mib.is_none() => {
                memory_mib = Some(number(value, 64, 65_536)?);
            }
            Some("--timeout-ms") if timeout_ms.is_none() => {
                timeout_ms = Some(number(value, 1, 600_000)?);
            }
            _ => return Err(invalid()),
        }
    }
    Ok(Options {
        parent,
        lean_root,
        memory_bytes: memory_mib.unwrap_or(6144) * 1024 * 1024,
        timeout: Duration::from_millis(timeout_ms.unwrap_or(60_000)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn defaults_convert_mib_and_milliseconds() {
        let options = parse(&args("/delegated /toolchain")).unwrap();
        assert_eq!(options.memory_bytes, 6_u64 * 1024 * 1024 * 1024);
        assert_eq!(options.timeout, Duration::from_secs(60));
    }

    #[test]
    fn both_flags_accept_their_boundaries_in_either_order() {
        let low = parse(&args("/g /l --timeout-ms 1 --memory-mib 64")).unwrap();
        assert_eq!(low.memory_bytes, 64 * 1024 * 1024);
        assert_eq!(low.timeout, Duration::from_millis(1));
        let high = parse(&args("/g /l --memory-mib 65536 --timeout-ms 600000")).unwrap();
        assert_eq!(high.memory_bytes, 1_u64 << 36);
        assert_eq!(high.timeout, Duration::from_secs(600));
    }

    /// The README defers to USAGE, so its numbers must be the enforced ones.
    #[test]
    fn usage_states_the_enforced_ranges_and_defaults() {
        let default = parse(&args("/g /l")).unwrap();
        for (label, flag, fallback) in [
            (
                "Memory: ",
                "--memory-mib",
                default.memory_bytes / 1024 / 1024,
            ),
            (
                "Timeout: ",
                "--timeout-ms",
                default.timeout.as_millis() as u64,
            ),
        ] {
            let text = USAGE.split(label).nth(1).unwrap();
            let (range, rest) = text.split_once(' ').unwrap();
            let (low, high) = range.split_once("..").unwrap();
            let (low, high): (u64, u64) = (low.parse().unwrap(), high.parse().unwrap());
            let accepts = |n: u64| parse(&args(&format!("/g /l {flag} {n}"))).is_ok();
            assert!(accepts(low) && accepts(high), "{label}");
            assert!(!accepts(low - 1) && !accepts(high + 1), "{label}");
            assert!(rest.contains(&format!("(default {fallback})")), "{label}");
        }
    }

    #[test]
    fn malformed_options_never_disable_a_limit() {
        for line in [
            "",
            "/g",
            "g /l",
            "/g l",
            "/g /l --memory-mib",
            "/g /l --timeout-ms 0",
            "/g /l --timeout-ms 600001",
            "/g /l --memory-mib 63",
            "/g /l --memory-mib 65537",
            "/g /l --timeout-ms -1",
            "/g /l --timeout-ms 9 --timeout-ms 8",
            "/g /l --memory-mib 128 --memory-mib 129",
            "/g /l --other 1",
            "/g /l --memory-mib max",
        ] {
            assert!(parse(&args(line)).is_err(), "{line}");
        }
    }
}
