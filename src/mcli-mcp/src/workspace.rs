//! Where a call may write. Only the person's side of the session says so: the
//! directory the server was started in and the client's roots. An argument of a
//! tool call can point inside these, never add to them.

#![allow(deprecated)] // Roots are deprecated in the newest protocol revision.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mcli_inject::workspace_root;
use rmcp::service::Peer;
use rmcp::RoleServer;

const ROOTS_WAIT: Duration = Duration::from_secs(2);
const MAX_ROOTS: usize = 16;

/// The file system root, the home directory and what holds it are too wide to
/// write anywhere in.
fn too_wide(dir: &Path, user_home: Option<&Path>) -> bool {
    let home = user_home.and_then(|h| h.canonicalize().ok());
    dir.parent().is_none() || home.is_some_and(|h| h.starts_with(dir))
}

/// The repository around the server's working directory.
pub(crate) fn of_cwd(cwd: &Path, user_home: Option<&Path>) -> Option<PathBuf> {
    workspace_root(cwd).filter(|root| !too_wide(root, user_home))
}

/// The working directory's repository first, then each root of the client.
pub(crate) async fn all(
    cwd: &Path,
    user_home: Option<&Path>,
    peer: &Peer<RoleServer>,
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = of_cwd(cwd, user_home).into_iter().collect();
    let declares = peer
        .peer_info()
        .is_some_and(|info| info.capabilities.roots.is_some());
    if !declares {
        return roots;
    }
    let Ok(Ok(listed)) = tokio::time::timeout(ROOTS_WAIT, peer.list_roots()).await else {
        return roots;
    };
    for root in listed.roots.into_iter().take(MAX_ROOTS) {
        let dir = reqwest::Url::parse(&root.uri)
            .ok()
            .filter(|url| url.scheme() == "file")
            .and_then(|url| url.to_file_path().ok())
            .and_then(|path| path.canonicalize().ok())
            .filter(|path| path.is_dir() && !too_wide(path, user_home));
        if let Some(dir) = dir.filter(|dir| !roots.contains(dir)) {
            roots.push(dir);
        }
    }
    roots
}
