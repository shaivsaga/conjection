#![forbid(unsafe_code)]

#[cfg(not(target_os = "linux"))]
compile_error!("lean-sandbox-verifier requires Linux");

mod cgroup;
mod options;
mod sandbox;
mod supervisor;

use std::env;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::ExitCode;

fn run(args: &[OsString]) -> io::Result<u8> {
    match args {
        [help] if help == "--help" => {
            println!("{}", options::USAGE);
            Ok(0)
        }
        [mode, leaf, root] if mode == sandbox::WORKER => {
            sandbox::worker(Path::new(leaf), Path::new(root))?;
            Err(io::Error::other("worker failed to replace itself"))
        }
        _ => {
            let options = options::parse(args)?;
            let input = sandbox::read_module(io::stdin().lock())?;
            let report = supervisor::run(&options, input)?;
            let (label, code) = report.outcome.label_and_code();
            println!(
                "outcome={label} elapsed_ms={} oom_kills={}",
                report.elapsed.as_millis(),
                report.oom_kills,
            );
            Ok(code)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("lean-sandbox-verifier: {error}");
            ExitCode::from(2)
        }
    }
}
