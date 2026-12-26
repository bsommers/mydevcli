//! Starting a digest-pinned command so that the bytes run are the bytes hashed.
//!
//! On Linux the file is read once, and what was read is hashed, copied into a
//! sealed memory file and executed from there. Neither replacing the file nor
//! rewriting it in place changes what runs.
//!
//! Elsewhere there is no way to execute what was checked: the file is hashed
//! and then run by path, so whoever can write it can swap it in between.

use std::path::Path;

use tokio::process::Command;

const MISMATCH: &str = "the command does not match its pinned digest";

/// The command that runs `command` if its content has the digest `pinned`.
/// The error is why it was not started.
#[cfg(not(target_os = "linux"))]
pub fn pinned_command(command: &Path, pinned: &str) -> Result<Command, &'static str> {
    if !matches!(super::approved::file_digest(command), Ok(found) if found == pinned) {
        return Err(MISMATCH);
    }
    Ok(Command::new(command))
}

/// The command that runs `command` if its content has the digest `pinned`.
/// The error is why it was not started.
///
/// A `#!` script sees `/proc/self/fd/N` as `$0` and inherits that descriptor,
/// because its interpreter opens it. A native binary keeps `command` as
/// `argv[0]` and inherits nothing extra.
#[cfg(target_os = "linux")]
pub fn pinned_command(command: &Path, pinned: &str) -> Result<Command, &'static str> {
    use std::os::fd::AsRawFd;

    use rustix::io::{fcntl_setfd, FdFlags};

    const UNRUNNABLE: &str = "the command could not be run";
    let bytes = read_executable(command).map_err(|_| UNRUNNABLE)?;
    if super::approved::digest(&bytes) != pinned {
        return Err(MISMATCH);
    }
    let sealed = seal(&bytes).map_err(|_| UNRUNNABLE)?;
    let script = bytes.starts_with(b"#!");
    let mut process = Command::new(format!("/proc/self/fd/{}", sealed.as_raw_fd()));
    process.arg0(command);
    // SAFETY: between fork and exec this makes one `fcntl` call, which is
    // async-signal-safe, and allocates nothing.
    unsafe {
        // The closure owns the descriptor, keeping it open until the start.
        process.pre_exec(move || {
            if script {
                fcntl_setfd(&sealed, FdFlags::empty())?;
            }
            Ok(())
        });
    }
    Ok(process)
}

/// The content of an executable file, all from one open descriptor.
#[cfg(target_os = "linux")]
fn read_executable(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;

    let mut file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    // The copy is executable whatever the original was.
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// A memory file holding `bytes` that nothing can change any more.
#[cfg(target_os = "linux")]
fn seal(bytes: &[u8]) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::io::Write;

    use rustix::fs::{fcntl_add_seals, memfd_create, MemfdFlags, SealFlags};
    use rustix::io::{fcntl_dupfd_cloexec, Errno};

    let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
    let memfd = match memfd_create("mcli-pinned", flags | MemfdFlags::EXEC) {
        // Kernels before 6.3 do not know the flag, and need none.
        Err(Errno::INVAL) => memfd_create("mcli-pinned", flags),
        made => made,
    }?;
    let mut file = std::fs::File::from(memfd);
    file.write_all(bytes)?;
    fcntl_add_seals(
        &file,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )?;
    // Clear of the standard streams, which the start replaces.
    Ok(fcntl_dupfd_cloexec(&file, 3)?)
}
