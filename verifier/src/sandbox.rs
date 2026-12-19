//! Build a fixed Bubblewrap command. Submission bytes only travel on stdin.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cgroup;

pub const WORKER: &str = "--after-placement";
pub const PERMIT: u8 = 1;
const INPUT_LIMIT: u64 = 1024 * 1024;
const BWRAP: &str = "/usr/bin/bwrap";

pub fn read_module(input: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(INPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "input exceeds 1 MiB",
        ));
    }
    if !(bytes.starts_with(b"module\n") || bytes.starts_with(b"module\r\n"))
        || bytes.contains(&0)
        || std::str::from_utf8(&bytes).is_err()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected UTF-8 source with 'module' alone on the first line",
        ));
    }
    Ok(bytes)
}

fn ordinary_executable(mode: u32) -> bool {
    mode & 0o111 != 0 && mode & 0o6002 == 0
}

fn trusted_binary(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && ordinary_executable(m.mode()))
}

pub fn check_bubblewrap() -> io::Result<()> {
    if !trusted_binary(Path::new(BWRAP)) {
        return Err(io::Error::other(
            "expected an executable, non-setuid Bubblewrap at /usr/bin/bwrap",
        ));
    }
    Ok(())
}

pub fn toolchain(root: &Path) -> io::Result<PathBuf> {
    let root = root.canonicalize()?;
    let binary = root.join("bin/lean").canonicalize()?;
    let libs = root.join("lib").canonicalize()?;
    let init = libs.join("lean/Init.olean").canonicalize()?;
    if root.parent().is_none()
        || !binary.starts_with(&root)
        || !trusted_binary(&binary)
        || libs == root
        || !libs.starts_with(&root)
        || !init.starts_with(&libs)
        || !init.is_file()
    {
        return Err(io::Error::other(
            "expected a self-contained Lean distribution",
        ));
    }
    Ok(root)
}

fn command(root: &Path) -> Command {
    let mut cmd = Command::new(BWRAP);
    cmd.env_clear().current_dir("/");
    cmd.args([
        "--die-with-parent",
        "--new-session",
        "--unshare-user",
        "--disable-userns",
        "--unshare-pid",
        "--unshare-net",
        "--unshare-ipc",
        "--unshare-uts",
        "--hostname",
        "sandbox",
        "--unshare-cgroup",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "LANG",
        "C.UTF-8",
        "--setenv",
        "PATH",
        "/lean/bin",
        "--setenv",
        "LEAN_SYSROOT",
        "/lean",
        "--setenv",
        "LEAN_PATH",
        "/lean/lib/lean",
        "--ro-bind",
        "/lib",
        "/lib",
        "--ro-bind",
        "/usr/lib",
        "/usr/lib",
        "--ro-bind-try",
        "/lib64",
        "/lib64",
        "--ro-bind-try",
        "/usr/lib64",
        "/usr/lib64",
    ]);
    cmd.arg("--ro-bind")
        .arg(root.join("bin/lean"))
        .arg("/lean/bin/lean");
    cmd.arg("--ro-bind").arg(root.join("lib")).arg("/lean/lib");
    cmd.args([
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--remount-ro",
        "/proc",
        "--size",
        "67108864",
        "--tmpfs",
        "/tmp",
        "--dir",
        "/work",
        "--ro-bind-data",
        "0",
        "/work/Submission.lean",
        "--remount-ro",
        "/",
        "--chdir",
        "/work",
        "--",
        "/lean/bin/lean",
        "-j1",
        "/work/Submission.lean",
    ]);
    cmd
}

// A buffered reader could consume some of the source before Bubblewrap reads fd 0.
fn read_permit(mut input: impl Read) -> io::Result<()> {
    let mut byte = [0_u8];
    input.read_exact(&mut byte)?;
    if byte != [PERMIT] {
        return Err(io::Error::other("invalid worker permit"));
    }
    Ok(())
}

pub fn worker(leaf: &Path, root: &Path) -> io::Result<()> {
    let fd = io::stdin().as_fd().try_clone_to_owned()?;
    read_permit(File::from(fd))?;
    cgroup::check_membership(leaf, std::process::id())?;
    check_bubblewrap()?;
    let root = toolchain(root)?;
    // exec replaces this trusted bootstrap in place, retaining cgroup membership.
    Err(command(&root).exec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Vec<String> {
        let cmd = command(Path::new("/opt/release with spaces"));
        assert_eq!(cmd.get_program(), BWRAP);
        cmd.get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn has(args: &[String], pattern: &[&str]) -> bool {
        args.windows(pattern.len()).any(|window| {
            window
                .iter()
                .map(String::as_str)
                .eq(pattern.iter().copied())
        })
    }

    #[test]
    fn reject_special_and_world_writable_executables() {
        assert!(ordinary_executable(0o100755));
        assert!(ordinary_executable(0o100700));
        for mode in [0o100644, 0o104755, 0o102755, 0o100777] {
            assert!(!ordinary_executable(mode));
        }
    }

    #[test]
    fn reader_keeps_module_source_intact() {
        for code in [
            "module\nexample : True := by trivial\n",
            "module\r\nimport Lean\r\n",
        ] {
            assert_eq!(read_module(code.as_bytes()).unwrap(), code.as_bytes());
        }
    }

    #[test]
    fn invalid_or_oversized_source_is_rejected() {
        for bad in [
            "",
            "moduleX\n",
            "module -- comment\n",
            "import Lean\n",
            "module\n\0",
        ] {
            assert!(read_module(bad.as_bytes()).is_err());
        }
        assert!(read_module(&b"module\n\xff"[..]).is_err());
        let mut bytes = b"module\n".to_vec();
        bytes.resize(INPUT_LIMIT as usize, b' ');
        assert!(read_module(bytes.as_slice()).is_ok());
        bytes.push(b'x');
        assert!(read_module(bytes.as_slice()).is_err());
    }

    #[test]
    fn gate_consumes_exactly_one_byte_and_fails_on_eof() {
        let mut stream = &b"\x01module\n"[..];
        read_permit(&mut stream).unwrap();
        assert_eq!(stream, b"module\n");
        assert!(read_permit(io::empty()).is_err());
        assert!(read_permit(&b"module\n"[..]).is_err());
    }

    #[test]
    fn duplicated_descriptor_leaves_the_module_for_the_original_reader() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;

        let (mut writer, mut reader) = UnixStream::pair().unwrap();
        writer.write_all(b"\x01module\n").unwrap();
        drop(writer);
        let fd = reader.as_fd().try_clone_to_owned().unwrap();
        read_permit(File::from(fd)).unwrap();
        let mut body = Vec::new();
        reader.read_to_end(&mut body).unwrap();
        assert_eq!(body, b"module\n");
    }

    #[test]
    fn namespaces_are_required_and_network_is_private() {
        let args = args();
        for flag in [
            "--unshare-user",
            "--disable-userns",
            "--unshare-pid",
            "--unshare-net",
            "--unshare-ipc",
            "--unshare-uts",
            "--unshare-cgroup",
            "--new-session",
            "--die-with-parent",
            "--clearenv",
        ] {
            assert!(has(&args, &[flag]), "{flag}");
        }
        assert!(has(&args, &["--cap-drop", "ALL"]));
        assert!(!has(&args, &["--share-net"]));
    }

    #[test]
    fn fixed_mounts_and_invocation_take_no_source_arguments() {
        let args = args();
        assert!(has(
            &args,
            &[
                "--ro-bind",
                "/opt/release with spaces/bin/lean",
                "/lean/bin/lean"
            ]
        ));
        assert!(has(
            &args,
            &["--ro-bind", "/opt/release with spaces/lib", "/lean/lib"]
        ));
        assert!(has(
            &args,
            &["--ro-bind-data", "0", "/work/Submission.lean"]
        ));
        assert!(has(&args, &["--remount-ro", "/"]));
        assert!(has(&args, &["--size", "67108864", "--tmpfs", "/tmp"]));
        for forbidden in ["--bind", "--dev-bind", "--bind-try", "--args", "--file"] {
            assert!(!has(&args, &[forbidden]));
        }
        for mount in args
            .windows(3)
            .filter(|row| matches!(row[0].as_str(), "--ro-bind" | "--ro-bind-try"))
        {
            assert!(!matches!(
                mount[1].as_str(),
                "/" | "/home" | "/usr" | "/etc" | "/sys" | "/run"
            ));
        }
        assert!(args.iter().rev().take(4).map(String::as_str).eq([
            "/work/Submission.lean",
            "-j1",
            "/lean/bin/lean",
            "--"
        ]));
    }
}
