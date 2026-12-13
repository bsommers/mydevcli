use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::{Env, ErrorCode, McliError};

/// Longest Unix socket path the OS accepts: `sun_path` less its terminating NUL.
const SOCKET_PATH_MAX: usize = if cfg!(target_os = "linux") { 107 } else { 103 };

/// Directories below the root that hold our state and are kept at mode 0700.
const STATE_DIRS: [&str; 3] = ["run", "cache", "telemetry"];

/// The per-user state directory: `$MCLI_HOME`, else `~/.mcli`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McliHome {
    root: PathBuf,
}

impl McliHome {
    pub fn resolve(env: &dyn Env) -> Result<Self, McliError> {
        let set = |key| env.var(key).filter(|v| !v.is_empty());
        let (source, root) = match (set("MCLI_HOME"), set("HOME")) {
            (Some(dir), _) => ("MCLI_HOME", PathBuf::from(dir)),
            (None, Some(dir)) => ("HOME", Path::new(&dir).join(".mcli")),
            (None, None) => {
                return Err(McliError::new(
                    ErrorCode::Environment,
                    "cannot locate the mcli home directory: HOME is not set",
                )
                .hint("set MCLI_HOME to an absolute path"))
            }
        };
        if !root.is_absolute() {
            return Err(McliError::new(
                ErrorCode::Path,
                format!("{source} must be an absolute path"),
            ));
        }
        let home = Self { root };
        let socket_len = home.socket().as_os_str().len();
        if socket_len > SOCKET_PATH_MAX {
            return Err(McliError::new(
                ErrorCode::Path,
                format!(
                    "socket path is {socket_len} bytes; the limit is {SOCKET_PATH_MAX}: {}",
                    home.socket().display()
                ),
            )
            .hint("set MCLI_HOME to a shorter path"));
        }
        Ok(home)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn socket(&self) -> PathBuf {
        self.root.join("run/mcli.sock")
    }
    pub fn cache_db(&self) -> PathBuf {
        self.root.join("cache/mcli.db")
    }
    pub fn wal_db(&self) -> PathBuf {
        self.root.join("telemetry/wal.db")
    }
    pub fn bootstrap(&self) -> PathBuf {
        self.root.join("bootstrap.yaml")
    }

    /// Create the state directories, and refuse any that another user owns or can write.
    pub fn ensure(&self) -> Result<(), McliError> {
        ensure_dir(&self.root, false)?;
        for name in STATE_DIRS {
            ensure_dir(&self.root.join(name), true)?;
        }
        Ok(())
    }
}

/// `private` directories are tightened to 0700; others keep their mode.
fn ensure_dir(path: &Path, private: bool) -> Result<(), McliError> {
    let io_err = |e: io::Error| McliError::new(ErrorCode::Io, format!("{}: {e}", path.display()));
    let refuse = |code, why: &str| Err(McliError::new(code, format!("{}: {why}", path.display())));
    let me = rustix::process::geteuid().as_raw();

    let link = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)
                .map_err(io_err)?;
            // The umask may have removed owner bits.
            fs::set_permissions(path, Permissions::from_mode(0o700)).map_err(io_err)?;
            fs::symlink_metadata(path).map_err(io_err)?
        }
        Err(e) => return Err(io_err(e)),
    };
    let meta = if link.is_symlink() {
        match fs::metadata(path) {
            Ok(target) => target,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return refuse(ErrorCode::Path, "is a dangling symlink")
            }
            Err(e) => return Err(io_err(e)),
        }
    } else {
        link.clone()
    };

    if !meta.is_dir() {
        return refuse(ErrorCode::Path, "is not a directory");
    }
    if link.uid() != me || meta.uid() != me {
        return refuse(ErrorCode::Permission, "is owned by another user");
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o022 != 0 {
        return refuse(ErrorCode::Permission, "is writable by other users");
    }
    if private && mode != 0o700 {
        fs::set_permissions(path, Permissions::from_mode(0o700)).map_err(io_err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorCode;
    use std::collections::HashMap;

    struct FakeEnv(HashMap<&'static str, String>);

    impl Env for FakeEnv {
        fn var(&self, key: &str) -> Option<std::ffi::OsString> {
            self.0.get(key).map(Into::into)
        }
    }

    fn resolve(vars: &[(&'static str, &str)]) -> Result<McliHome, McliError> {
        McliHome::resolve(&FakeEnv(
            vars.iter().map(|(k, v)| (*k, v.to_string())).collect(),
        ))
    }

    // 01-TC-01
    #[test]
    fn mcli_home_wins_and_empty_falls_back() {
        let set = resolve(&[("MCLI_HOME", "/srv/m"), ("HOME", "/home/u")]).unwrap();
        assert_eq!(set.root(), Path::new("/srv/m"));
        for vars in [
            &[("HOME", "/home/u")][..],
            &[("MCLI_HOME", ""), ("HOME", "/home/u")][..],
        ] {
            assert_eq!(resolve(vars).unwrap().root(), Path::new("/home/u/.mcli"));
        }
    }

    // 01-TC-01
    #[test]
    fn relative_paths_are_errors() {
        for vars in [
            &[("MCLI_HOME", "rel/dir"), ("HOME", "/home/u")][..],
            &[("HOME", "rel")][..],
        ] {
            assert_eq!(resolve(vars).unwrap_err().code, ErrorCode::Path);
        }
    }

    // 01-TC-02
    #[test]
    fn no_home_at_all_is_an_error_with_a_hint() {
        for vars in [&[][..], &[("HOME", "")][..]] {
            let err = resolve(vars).unwrap_err();
            assert_eq!(err.code, ErrorCode::Environment);
            assert!(err.hint.unwrap().contains("MCLI_HOME"));
        }
    }

    // 01-TC-03
    #[test]
    fn socket_path_limit_is_exact() {
        // "<root>/run/mcli.sock" adds 14 bytes to the root.
        let root_of = |len: usize| format!("/{}", "a".repeat(len - 1));
        let longest = root_of(SOCKET_PATH_MAX - 14);
        let ok = resolve(&[("MCLI_HOME", &longest)]).unwrap();
        assert_eq!(ok.socket().as_os_str().len(), SOCKET_PATH_MAX);

        let err = resolve(&[("MCLI_HOME", &root_of(SOCKET_PATH_MAX - 13))]).unwrap_err();
        assert_eq!(err.code, ErrorCode::Path);
        assert!(err.message.contains(&SOCKET_PATH_MAX.to_string()));
    }

    #[test]
    fn layout_is_under_the_root() {
        let home = resolve(&[("MCLI_HOME", "/srv/m")]).unwrap();
        assert_eq!(home.socket(), Path::new("/srv/m/run/mcli.sock"));
        assert_eq!(home.cache_db(), Path::new("/srv/m/cache/mcli.db"));
        assert_eq!(home.wal_db(), Path::new("/srv/m/telemetry/wal.db"));
        assert_eq!(home.bootstrap(), Path::new("/srv/m/bootstrap.yaml"));
    }
}
