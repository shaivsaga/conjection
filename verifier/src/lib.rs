//! One module-mode Lean check in a cgroup v2 leaf and Bubblewrap.
#![forbid(unsafe_code)]

#[cfg(not(target_os = "linux"))]
compile_error!("lean-sandbox-verifier requires Linux");

mod cgroup;
mod options;
mod sandbox;
mod supervisor;

pub use cgroup::check_parent;
pub use options::{parse, Options};
pub use sandbox::{check_bubblewrap, read_module, toolchain, worker, WORKER};
pub use supervisor::{run, Outcome, Report};
