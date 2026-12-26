//! The organisation document, `org-config.yaml` (ADR 0008). The bytes must come
//! from a bundle whose signature has been verified; this reads and checks the
//! content only.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;

use mcli_contracts::{
    OrgMcpServer, OrgMcpTool, RequiredPack, ServerTransport, DEFAULT_MCP_MAX_OUTPUT_BYTES,
    DEFAULT_MCP_TIMEOUT_MS,
};
use serde::de::value::{Error as ValueError, StrDeserializer};
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::{ConfigDoc, Layer, Parsed, RuleOverride, MAX_ENTRIES};

/// The largest document, and the most that its commands and arguments may add
/// up to once aliases are followed.
pub const MAX_ORG_BYTES: usize = 1024 * 1024;

const MAX_SERVERS: usize = 64;
const MAX_ARGS: usize = 64;
/// A rule id, pack name or server id.
const MAX_PATH_NAME: usize = 200;
const MAX_URL: usize = 2048;
/// A command or one argument.
const MAX_ARG: usize = 4096;
const MAX_SEQUENCE: u64 = (1 << 53) - 1;
const MAX_TIMEOUT_MS: u64 = 600_000;
const MAX_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct OrgDocument {
    /// Strictly increasing; the caller refuses one lower than it has seen.
    pub sequence: u64,
    /// The `Org` layer for [`crate::merge`] and [`crate::required_packs`].
    pub layer: Parsed,
    /// The approved upstream servers.
    pub servers: Vec<OrgMcpServer>,
}

// Read straight into bounded types, as `parse` does. Unlike there, anything
// unknown makes the whole document unusable.

trait Fields: Default {
    /// Reads the value of `key`; `false` if there is no such field.
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error>;
}

struct Obj<T>(T);

impl<'de, T: Fields> Deserialize<'de> for Obj<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<'de, T: Fields> Visitor<'de> for V<T> {
            type Value = Obj<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a mapping")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Obj<T>, A::Error> {
                let mut out = T::default();
                let mut seen = BTreeSet::new();
                // An unknown or repeated key ends the read, so `seen` stays small.
                while let Some(Text::<MAX_PATH_NAME>(key)) = map.next_key()? {
                    if seen.contains(&key) {
                        return Err(Error::custom(format!("{key:?} is set twice")));
                    }
                    if !out.field(&key, &mut map)? {
                        return Err(Error::custom(format!("unknown setting {key:?}")));
                    }
                    seen.insert(key);
                }
                Ok(Obj(out))
            }
        }
        de.deserialize_map(V(PhantomData))
    }
}

struct Text<const MAX: usize>(String);

impl<'de, const MAX: usize> Deserialize<'de> for Text<MAX> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V<const MAX: usize>;
        impl<const MAX: usize> Visitor<'_> for V<MAX> {
            type Value = Text<MAX>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a string of at most {MAX} bytes")
            }
            fn visit_str<E: Error>(self, text: &str) -> Result<Text<MAX>, E> {
                match text.len() <= MAX {
                    true => Ok(Text(text.to_owned())),
                    false => Err(E::custom("a value is too long")),
                }
            }
        }
        de.deserialize_str(V::<MAX>)
    }
}

struct List<T, const MAX: usize>(Vec<T>);

impl<'de, T: Deserialize<'de>, const MAX: usize> Deserialize<'de> for List<T, MAX> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V<T, const MAX: usize>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for V<T, MAX> {
            type Value = List<T, MAX>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a list of at most {MAX} entries")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(item) = seq.next_element()? {
                    if out.len() == MAX {
                        return Err(Error::custom("a list is too long"));
                    }
                    out.push(item);
                }
                Ok(List(out))
            }
        }
        de.deserialize_seq(V(PhantomData))
    }
}

struct Rules(BTreeMap<String, RuleOverride>);

impl<'de> Deserialize<'de> for Rules {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Rules;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a mapping of rules")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Rules, A::Error> {
                let mut rules = BTreeMap::new();
                while let Some(Text::<MAX_PATH_NAME>(id)) = map.next_key()? {
                    if !is_path_name(&id) {
                        return Err(Error::custom(format!("{id:?} is not a rule id")));
                    }
                    if rules.len() == MAX_ENTRIES || rules.contains_key(&id) {
                        return Err(Error::custom("too many rules, or one set twice"));
                    }
                    let Obj::<Rule>(rule) = map.next_value()?;
                    rules.insert(id, rule.0);
                }
                Ok(Rules(rules))
            }
        }
        de.deserialize_map(V)
    }
}

#[derive(Default)]
struct Rule(RuleOverride);

/// One of the spellings the other layers use, written as a plain string.
fn word<'de, T: Deserialize<'de>, A: MapAccess<'de>>(map: &mut A) -> Result<T, A::Error> {
    let Text::<32>(text) = map.next_value()?;
    T::deserialize(StrDeserializer::<ValueError>::new(&text)).map_err(A::Error::custom)
}

impl Fields for Rule {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "mode" => self.0.mode = Some(word(map)?),
            "on_unavailable" => self.0.on_unavailable = Some(word(map)?),
            "bypassable" => self.0.bypassable = Some(map.next_value()?),
            "downgradable" => self.0.downgradable = Some(map.next_value()?),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Top {
    api_version: Option<String>,
    kind: Option<String>,
    sequence: Option<u64>,
    tags: Vec<String>,
    rules: BTreeMap<String, RuleOverride>,
    require_packs: Vec<Obj<Pack>>,
    servers: Vec<Obj<Server>>,
}

impl Fields for Top {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "apiVersion" => self.api_version = Some(map.next_value::<Text<32>>()?.0),
            "kind" => self.kind = Some(map.next_value::<Text<32>>()?.0),
            "sequence" => self.sequence = Some(map.next_value()?),
            "tags" => {
                let tags = map.next_value::<List<Text<64>, MAX_ENTRIES>>()?;
                self.tags = tags.0.into_iter().map(|t| t.0).collect();
            }
            "rules" => self.rules = map.next_value::<Rules>()?.0,
            "require_packs" => {
                self.require_packs = map.next_value::<List<_, MAX_ENTRIES>>()?.0;
            }
            "mcp" => {
                self.servers = map
                    .next_value::<Obj<Mcp>>()?
                    .0
                    .servers
                    .ok_or_else(|| A::Error::custom("mcp needs servers"))?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Pack {
    name: Option<String>,
    min_version: Option<String>,
}

impl Fields for Pack {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "name" => self.name = Some(map.next_value::<Text<MAX_PATH_NAME>>()?.0),
            "min_version" => self.min_version = Some(map.next_value::<Text<MAX_PATH_NAME>>()?.0),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Mcp {
    servers: Option<Vec<Obj<Server>>>,
}

impl Fields for Mcp {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "servers" => self.servers = Some(map.next_value::<List<_, MAX_SERVERS>>()?.0),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Server {
    id: Option<String>,
    transport: Option<Transport>,
    tools: Option<Vec<Obj<Tool>>>,
    timeout_ms: Option<u64>,
    max_output_bytes: Option<u64>,
}

impl Fields for Server {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "id" => self.id = Some(map.next_value::<Text<MAX_PATH_NAME>>()?.0),
            "transport" => self.transport = Some(map.next_value::<Obj<Transport>>()?.0),
            "tools" => self.tools = Some(map.next_value::<List<_, MAX_ENTRIES>>()?.0),
            "timeout_ms" => self.timeout_ms = Some(map.next_value()?),
            "max_output_bytes" => self.max_output_bytes = Some(map.next_value()?),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Transport {
    stdio: Option<Stdio>,
    http: Option<Http>,
}

impl Fields for Transport {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "stdio" => self.stdio = Some(map.next_value::<Obj<Stdio>>()?.0),
            "http" => self.http = Some(map.next_value::<Obj<Http>>()?.0),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Stdio {
    command: Option<String>,
    args: Vec<String>,
    sha256: Option<String>,
}

impl Fields for Stdio {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "command" => self.command = Some(map.next_value::<Text<MAX_ARG>>()?.0),
            "args" => {
                let args = map.next_value::<List<Text<MAX_ARG>, MAX_ARGS>>()?;
                self.args = args.0.into_iter().map(|a| a.0).collect();
            }
            "sha256" => self.sha256 = Some(map.next_value::<Text<71>>()?.0),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Http {
    url: Option<String>,
}

impl Fields for Http {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "url" => self.url = Some(map.next_value::<Text<MAX_URL>>()?.0),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Tool {
    name: Option<String>,
    digest: Option<String>,
}

impl Fields for Tool {
    fn field<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        match key {
            "name" => self.name = Some(map.next_value::<Text<64>>()?.0),
            "digest" => self.digest = Some(map.next_value::<Text<71>>()?.0),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// Reads and checks one `org-config.yaml`. `Err` means none of it may be used.
pub fn parse_org(bytes: &[u8]) -> Result<OrgDocument, String> {
    if bytes.len() > MAX_ORG_BYTES {
        return Err("the document is too large".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let Obj::<Top>(top) = serde_norway::from_str(text).map_err(|e| e.to_string())?;
    if top.api_version.as_deref() != Some("mcli/v1") || top.kind.as_deref() != Some("OrgConfig") {
        return Err("not an mcli/v1 OrgConfig".into());
    }
    let sequence = top
        .sequence
        .filter(|s| (1..=MAX_SEQUENCE).contains(s))
        .ok_or("sequence must be a positive integer")?;
    if let Some(tag) = top.tags.iter().find(|t| !is_tag(t)) {
        return Err(format!("{tag:?} is not a tag"));
    }
    let doc = ConfigDoc {
        tags: top.tags,
        rules: top.rules,
        require_packs: required(top.require_packs)?,
        ..ConfigDoc::default()
    };
    Ok(OrgDocument {
        sequence,
        layer: Parsed {
            layer: Layer::Org,
            doc,
            refused: Vec::new(),
        },
        servers: servers(top.servers)?,
    })
}

fn required(packs: Vec<Obj<Pack>>) -> Result<Vec<RequiredPack>, String> {
    let mut names = BTreeSet::new();
    packs
        .into_iter()
        .map(|Obj(pack)| {
            let name = pack
                .name
                .filter(|n| is_path_name(n))
                .ok_or("a required pack needs a valid name")?;
            if !names.insert(name.clone()) {
                return Err(format!("pack {name:?} is required twice"));
            }
            if let Some(version) = &pack.min_version {
                semver::Version::parse(version)
                    .map_err(|_| format!("{name}: min_version is not a version"))?;
            }
            Ok(RequiredPack {
                name,
                min_version: pack.min_version,
            })
        })
        .collect()
}

fn servers(list: Vec<Obj<Server>>) -> Result<Vec<OrgMcpServer>, String> {
    let mut prefixes = BTreeSet::new();
    let mut size = 0;
    let mut out = Vec::new();
    for Obj(server) in list {
        let id = server
            .id
            .filter(|i| is_path_name(i))
            .ok_or("a server needs a valid id")?;
        // The same rules as `ApprovedServer::check` in `mcli-mcp`.
        let prefix = id.replace(['/', '.'], "-");
        if !is_tool_name(&prefix)
            || prefix.contains("__")
            || prefix.starts_with('_')
            || prefix.ends_with('_')
            || prefix.to_ascii_lowercase().starts_with("mcli")
        {
            return Err(format!("server id {id:?} cannot name tools"));
        }
        if !prefixes.insert(prefix) {
            return Err(format!(
                "{id}: another server has the same tool-name prefix"
            ));
        }
        let transport = match server.transport {
            Some(Transport {
                stdio: Some(stdio),
                http: None,
            }) => {
                let command = stdio
                    .command
                    .filter(|c| c.starts_with('/') && !c.contains('\0'))
                    .ok_or_else(|| format!("{id}: a stdio command must be an absolute path"))?;
                let sha256 = stdio
                    .sha256
                    .filter(|d| is_digest(d))
                    .ok_or_else(|| format!("{id}: a stdio server needs a sha256 digest"))?;
                if stdio.args.iter().any(|a| a.contains('\0')) {
                    return Err(format!("{id}: an argument holds a NUL"));
                }
                size += command.len() + stdio.args.iter().map(String::len).sum::<usize>();
                ServerTransport::Stdio {
                    command,
                    args: stdio.args,
                    sha256,
                }
            }
            Some(Transport {
                stdio: None,
                http: Some(http),
            }) => {
                let url = http.url.filter(|u| is_safe_url(u)).ok_or_else(|| {
                    format!("{id}: the URL must be https, or http to loopback, without credentials")
                })?;
                size += url.len();
                ServerTransport::Http { url }
            }
            _ => return Err(format!("{id}: transport is one of stdio and http")),
        };
        if size > MAX_ORG_BYTES {
            return Err("the document expands too far".into());
        }
        let mut names = BTreeSet::new();
        let tools = server
            .tools
            .ok_or_else(|| format!("{id}: a server needs a list of tools"))?
            .into_iter()
            .map(|Obj(tool)| {
                let name = tool
                    .name
                    .filter(|n| is_tool_name(n))
                    .ok_or_else(|| format!("{id}: a tool needs a valid name"))?;
                if !names.insert(name.clone()) {
                    return Err(format!("{id}: tool {name:?} is listed twice"));
                }
                let digest = tool
                    .digest
                    .filter(|d| is_digest(d))
                    .ok_or_else(|| format!("{id}: tool {name} needs a sha256 digest"))?;
                Ok(OrgMcpTool { name, digest })
            })
            .collect::<Result<_, String>>()?;
        let limit = |value: Option<u64>, default, max| {
            let value = value.unwrap_or(default);
            match (1..=max).contains(&value) {
                true => Ok(value),
                false => Err(format!("{id}: a limit is out of range")),
            }
        };
        let timeout_ms = limit(server.timeout_ms, DEFAULT_MCP_TIMEOUT_MS, MAX_TIMEOUT_MS)?;
        let max_output_bytes = limit(
            server.max_output_bytes,
            DEFAULT_MCP_MAX_OUTPUT_BYTES,
            MAX_OUTPUT_BYTES,
        )?;
        out.push(OrgMcpServer {
            id,
            transport,
            tools,
            timeout_ms,
            max_output_bytes,
        });
    }
    Ok(out)
}

fn is_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Slash-separated parts, each starting with a letter or digit.
fn is_path_name(name: &str) -> bool {
    name.len() <= MAX_PATH_NAME
        && name.split('/').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphanumeric())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
}

fn is_tag(tag: &str) -> bool {
    is_path_name(tag) && !tag.contains('/') && tag.len() <= 64 && tag == tag.to_ascii_lowercase()
}

fn is_digest(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// `https`, or `http` to loopback, without credentials. Stricter than the parser:
/// nothing it would trim or rewrite is accepted.
fn is_safe_url(text: &str) -> bool {
    let plain = !text.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\');
    let authority = text
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(rest));
    let Ok(url) = url::Url::parse(text) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']);
    let loopback = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    plain
        && authority.is_some_and(|a| !a.is_empty() && !a.contains('@'))
        && (url.scheme() == "https" || (url.scheme() == "http" && loopback))
}
