//! The files a request asks about.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use mcli_contracts::{FileStatus, HookEvalRequest, Payload, StagedFile};
use mcli_domain::host::EvalError;

use crate::MAX_CONTENT_BYTES;

pub(crate) struct Source {
    /// As the request named it, for findings.
    pub path: String,
    /// Below the workspace root; `None` if outside, where nothing is patched.
    pub relative: Option<String>,
    pub content: String,
    /// The content is exactly the file's bytes, so a patch can apply to it.
    pub exact: bool,
}

/// `path` below `root`, using `/` and no `..`.
pub(crate) fn relative(root: &str, path: &str) -> Option<String> {
    let path = Path::new(path);
    let path = if path.is_absolute() {
        path.strip_prefix(root).ok()?
    } else {
        path
    };
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => parts.push(name.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let joined = parts.join("/");
    (!joined.is_empty() && !joined.contains(char::is_control)).then_some(joined)
}

/// The request's files that `wanted` accepts. Too large or unreadable is an
/// error: a file must never pass because it was not looked at.
pub(crate) fn collect(
    req: &HookEvalRequest,
    deadline: Instant,
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<Source>, EvalError> {
    match &req.payload {
        Payload::FileWrite { path, content } if wanted(path) => {
            if content.len() > MAX_CONTENT_BYTES {
                return Err(EvalError("file is over the size limit".into()));
            }
            Ok(vec![Source {
                path: path.clone(),
                relative: relative(&req.workspace_root, path),
                content: content.clone(),
                exact: true,
            }])
        }
        Payload::Git { staged } => {
            let files: Vec<&StagedFile> = staged
                .iter()
                .filter(|f| f.status != FileStatus::Deleted && wanted(&f.path))
                .collect();
            if files.is_empty() {
                return Ok(Vec::new());
            }
            blobs(&req.workspace_root, &files, deadline)
        }
        _ => Ok(Vec::new()),
    }
}

/// Kills and reaps git however the read ends.
struct Git(Child);

impl Drop for Git {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The staged content, from one `git cat-file`. It runs no hooks or filters.
fn blobs(root: &str, files: &[&StagedFile], deadline: Instant) -> Result<Vec<Source>, EvalError> {
    let failed = || EvalError("a staged file could not be read".into());
    let child = Command::new("git")
        .args(["-C", root, "cat-file", "--batch"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        // A partial clone would otherwise fetch over the network (G1).
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    let mut git = Git(child);
    let mut stdin = git.0.stdin.take().ok_or_else(failed)?;
    let mut stdout = BufReader::new(git.0.stdout.take().ok_or_else(failed)?);

    let mut sources = Vec::with_capacity(files.len());
    for file in files {
        if Instant::now() >= deadline {
            return Err(EvalError("deadline passed".into()));
        }
        let sha = &file.blob_sha;
        if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failed());
        }
        // One at a time, so neither side can fill the other's pipe.
        writeln!(stdin, "{sha}").map_err(|_| failed())?;
        let mut header = String::new();
        stdout.read_line(&mut header).map_err(|_| failed())?;
        let mut fields = header.split_whitespace().skip(1);
        if fields.next() != Some("blob") {
            return Err(failed());
        }
        let size: usize = fields
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(failed)?;
        if size > MAX_CONTENT_BYTES {
            return Err(EvalError("file is over the size limit".into()));
        }
        let mut bytes = vec![0; size + 1];
        stdout.read_exact(&mut bytes).map_err(|_| failed())?;
        bytes.pop();
        let exact = std::str::from_utf8(&bytes).is_ok();
        sources.push(Source {
            path: file.path.clone(),
            relative: relative(root, &file.path),
            content: String::from_utf8_lossy(&bytes).into_owned(),
            exact,
        });
    }
    Ok(sources)
}
