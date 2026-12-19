use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::{cgroup::Scope, options::Options, sandbox};

const POLL: Duration = Duration::from_millis(5);
const REAP_LIMIT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    ExitedZero,
    Failed,
    Timeout,
    Oom,
}

impl Outcome {
    fn classify(exit_success: Option<bool>, oom_kills: u64) -> Self {
        if oom_kills > 0 {
            return Self::Oom;
        }
        match exit_success {
            Some(true) => Self::ExitedZero,
            Some(false) => Self::Failed,
            None => Self::Timeout,
        }
    }

    pub fn label_and_code(&self) -> (&'static str, u8) {
        match self {
            Self::ExitedZero => ("exited_zero", 0),
            Self::Failed => ("failed", 1),
            Self::Timeout => ("timeout", 124),
            Self::Oom => ("oom_kill", 137),
        }
    }
}

pub struct Report {
    pub outcome: Outcome,
    pub elapsed: Duration,
    pub oom_kills: u64,
}

struct Completion {
    status: Option<ExitStatus>,
    writer: JoinHandle<io::Result<()>>,
}

fn wait(child: &mut Child, start: Instant, limit: Duration) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = limit.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        thread::sleep(POLL.min(remaining));
    }
}

fn submit(
    child: &mut Child,
    scope: &Scope,
    input: Vec<u8>,
    start: Instant,
    timeout: Duration,
) -> io::Result<Completion> {
    // The only code running in the child so far is our blocking bootstrap.
    scope.attach(child.id())?;
    let mut pipe = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing input pipe"))?;
    // A blocked pipe must not delay the supervisor's deadline.
    let writer = thread::Builder::new().spawn(move || {
        pipe.write_all(&[sandbox::PERMIT])?;
        pipe.write_all(&input)
    })?;
    let status = wait(child, start, timeout)?;
    Ok(Completion { status, writer })
}

fn launch(
    scope: &Scope,
    root: &Path,
    input: Vec<u8>,
    start: Instant,
    timeout: Duration,
) -> io::Result<Completion> {
    let mut child = Command::new(env::current_exe()?)
        .arg(sandbox::WORKER)
        .arg(scope.path())
        .arg(root)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let result = submit(&mut child, scope, input, start, timeout);
    if !matches!(
        &result,
        Ok(Completion {
            status: Some(_),
            ..
        })
    ) {
        // Placement itself might have failed. Cover both the direct child and
        // any descendants already in the scope, then reap the direct child.
        let _ = child.kill();
        let _ = scope.kill();
        if wait(&mut child, Instant::now(), REAP_LIMIT)?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "worker did not exit",
            ));
        }
    }
    result
}

pub fn run(options: &Options, input: Vec<u8>) -> io::Result<Report> {
    if fs::metadata("/proc/self")?.uid() == 0 {
        return Err(io::Error::other(
            "use an unprivileged account with a delegated cgroup",
        ));
    }
    sandbox::check_bubblewrap()?;
    let root = sandbox::toolchain(&options.lean_root)?;
    let scope = Scope::create(&options.parent, options.memory_bytes)?;
    let start = Instant::now();
    let result = launch(&scope, &root, input, start, options.timeout);
    let elapsed = start.elapsed();

    // Drain even after normal exit. A surviving descendant could hold the
    // input pipe open, so only join the writer after confirming emptiness.
    let oom_kills = scope.finish()?;
    let completion = result?;
    let delivered = completion
        .writer
        .join()
        .map_err(|_| io::Error::other("input writer panicked"))?;
    let outcome = Outcome::classify(completion.status.map(|s| s.success()), oom_kills);
    if outcome == Outcome::ExitedZero {
        delivered?;
    }
    Ok(Report {
        outcome,
        elapsed,
        oom_kills,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernel_oom_event_takes_precedence_over_the_observed_exit() {
        for result in [None, Some(false), Some(true)] {
            assert_eq!(Outcome::classify(result, 1), Outcome::Oom);
        }
    }

    #[test]
    fn status_and_timeout_are_distinct_without_an_oom_event() {
        assert_eq!(Outcome::classify(Some(true), 0), Outcome::ExitedZero);
        assert_eq!(Outcome::classify(Some(false), 0), Outcome::Failed);
        assert_eq!(Outcome::classify(None, 0), Outcome::Timeout);
    }

    #[test]
    fn only_a_clean_exit_reports_zero() {
        assert_eq!(Outcome::ExitedZero.label_and_code(), ("exited_zero", 0));
        assert_eq!(Outcome::Failed.label_and_code(), ("failed", 1));
        assert_eq!(Outcome::Timeout.label_and_code(), ("timeout", 124));
        assert_eq!(Outcome::Oom.label_and_code(), ("oom_kill", 137));
    }
}
