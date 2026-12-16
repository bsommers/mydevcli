//! `mcli org build --probe`: ask each server of a publisher's document what its
//! tools say, and record the digests the daemon will hold them to.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use mcli_config::{parse_org, MAX_ORG_BYTES};
use mcli_contracts::{OrgMcpServer, ServerTransport};
use mcli_core::{Env, ErrorCode, McliError};
use mcli_mcp::rmcp::model::{PaginatedRequestParams, Tool};
use mcli_mcp::rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use mcli_mcp::rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use mcli_mcp::rmcp::ServiceExt;
use mcli_mcp::upstream::{file_digest, pinned_command, tool_digest};
use serde_norway::Value;

use crate::cmd::sync::clean;
use crate::patches;

/// The most one message may take, and the most pages of one listing: the
/// daemon-side limits of `mcli mcp serve`.
const LISTING_BYTES: usize = 1024 * 1024;
const MAX_PAGES: usize = 20;
/// What a stdio server inherits, here as when it is served.
const INHERITED: [&str; 6] = [
    "PATH",
    "HOME",
    "LANG",
    "TMPDIR",
    "SystemRoot",
    "USERPROFILE",
];

pub(super) struct Probed {
    pub server: String,
    pub tool: String,
    pub digest: String,
    pub changed: bool,
}

fn failed(why: impl std::fmt::Display) -> McliError {
    McliError::new(ErrorCode::Io, format!("probe: {}", clean(&why.to_string())))
}

/// The tools of one server entry of the document.
fn tools(document: &mut Value, server: usize) -> Option<&mut Vec<Value>> {
    document
        .get_mut("mcp")?
        .get_mut("servers")?
        .get_mut(server)?
        .get_mut("tools")?
        .as_sequence_mut()
}

fn text_of(document: &Value) -> Result<String, McliError> {
    serde_norway::to_string(document).map_err(failed)
}

/// Records the digest of every listed tool in `file`, rewriting it only if one
/// differs. Comments do not survive a rewrite. A tool that is not listed is
/// never added: the list is the publisher's decision.
pub(super) fn record(env: &dyn Env, file: &Path) -> Result<Vec<Probed>, McliError> {
    let about = |e: &dyn std::fmt::Display| failed(format!("{}: {e}", file.display()));
    if !fs::metadata(file).map_err(|e| about(&e))?.is_file() {
        return Err(about(&"not a regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(file)
        .and_then(|f| f.take(MAX_ORG_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| about(&e))?;
    if bytes.len() > MAX_ORG_BYTES {
        return Err(about(&"the document is too large"));
    }
    let mut document: Value = serde_norway::from_slice(&bytes).map_err(|e| about(&e))?;
    // A new tool has no digest yet; the rest must be right before anything runs.
    let placeholder = format!("sha256:{}", "0".repeat(64));
    let mut server = 0;
    while let Some(list) = tools(&mut document, server) {
        for tool in list.iter_mut().filter_map(Value::as_mapping_mut) {
            tool.entry("digest".into())
                .or_insert_with(|| placeholder.clone().into());
        }
        server += 1;
    }
    let checked = parse_org(text_of(&document)?.as_bytes()).map_err(|e| about(&e))?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(failed)?;
    let mut probed = Vec::new();
    for (i, server) in checked.servers.iter().enumerate() {
        let offered = runtime.block_on(async {
            let limit = Duration::from_millis(server.timeout_ms);
            tokio::time::timeout(limit, list(env, server))
                .await
                .unwrap_or_else(|_| Err(failed(format!("{}: timed out", server.id))))
        })?;
        let digests = digests(&server.id, offered)?;
        for (j, tool) in server.tools.iter().enumerate() {
            let Some(digest) = digests.get(&tool.name) else {
                let names: Vec<&str> = digests.keys().map(String::as_str).collect();
                return Err(failed(format!(
                    "{} offers no tool {}; it offers: {}",
                    server.id,
                    tool.name,
                    names.join(", ")
                )));
            };
            let changed = *digest != tool.digest;
            if let Some(entry) = tools(&mut document, i)
                .and_then(|list| list.get_mut(j))
                .and_then(Value::as_mapping_mut)
            {
                entry.insert("digest".into(), digest.clone().into());
            }
            probed.push(Probed {
                server: server.id.clone(),
                tool: tool.name.clone(),
                digest: digest.clone(),
                changed,
            });
        }
    }
    if probed.iter().any(|p| p.changed) {
        let text = text_of(&document)?;
        parse_org(text.as_bytes()).map_err(|e| about(&e))?;
        patches::replace(file, text.as_bytes(), 0o644).map_err(|e| about(&e))?;
    }
    Ok(probed)
}

/// The digest of each tool, as `mcli mcp serve` computes it.
fn digests(server: &str, offered: Vec<Tool>) -> Result<BTreeMap<String, String>, McliError> {
    let mut out = BTreeMap::new();
    for tool in offered {
        let schema = serde_json::Value::Object((*tool.input_schema).clone());
        let digest = tool_digest(&tool.description.unwrap_or_default(), &schema);
        if schema["type"] != "object" {
            continue;
        }
        let name = tool.name.to_string();
        if out
            .insert(name.clone(), digest.clone())
            .is_some_and(|d| d != digest)
        {
            return Err(failed(format!("{server} offers {name} twice, differently")));
        }
    }
    Ok(out)
}

async fn list(env: &dyn Env, server: &OrgMcpServer) -> Result<Vec<Tool>, McliError> {
    let at = |why: &dyn std::fmt::Display| failed(format!("{}: {why}", server.id));
    let service = match &server.transport {
        ServerTransport::Stdio {
            command,
            args,
            sha256,
        } => {
            let command = Path::new(command);
            let found = file_digest(command).map_err(|e| at(&e))?;
            if found != *sha256 {
                return Err(at(&format!(
                    "the document pins {sha256}, but {} is {found}",
                    command.display()
                )));
            }
            let mut process = pinned_command(command, sha256).map_err(|e| at(&e))?;
            process.args(args).env_clear().kill_on_drop(true);
            for name in INHERITED {
                if let Some(value) = env.var(name) {
                    process.env(name, value);
                }
            }
            if let Some(directory) = command.parent() {
                process.current_dir(directory);
            }
            let (transport, _) = TokioChildProcess::builder(process)
                .stderr(Stdio::null())
                .max_line_length(LISTING_BYTES)
                .spawn()
                .map_err(|e| at(&e))?;
            ().serve(transport).await.map_err(|e| at(&e))?
        }
        ServerTransport::Http { url } => {
            // As when served: no redirect, and loopback never through a proxy.
            let mut http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
            if url.starts_with("http://") {
                http = http.no_proxy();
            }
            let http = http.build().map_err(|e| at(&e))?;
            let mut config = StreamableHttpClientTransportConfig::with_uri(url.as_str());
            config.max_json_response_size = LISTING_BYTES;
            config.max_sse_event_size = LISTING_BYTES;
            let transport = StreamableHttpClientTransport::with_client(http, config);
            ().serve(transport).await.map_err(|e| at(&e))?
        }
    };
    let mut tools = Vec::new();
    let mut cursor = None;
    for _ in 0..MAX_PAGES {
        let request = PaginatedRequestParams::default().with_cursor(cursor);
        let page = service
            .peer()
            .list_tools(Some(request))
            .await
            .map_err(|e| at(&e))?;
        tools.extend(page.tools);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    Ok(tools)
}
