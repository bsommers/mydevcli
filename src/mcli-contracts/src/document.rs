//! Loading untrusted documents: size, depth, schema, then meaning.

use std::fmt;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use mcli_core::{ErrorCode, McliError};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

pub const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_DEPTH: usize = 64;
const MAX_FAULTS: usize = 50;

/// One thing wrong with a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// JSON pointer to the value, empty for the document itself.
    pub field: String,
    pub message: String,
}

impl Fault {
    pub(crate) fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = if self.field.is_empty() {
            "/"
        } else {
            &self.field
        };
        write!(f, "{at}: {}", self.message)
    }
}

macro_rules! kinds {
    ($($variant:ident = $name:literal, $source:expr, $component:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Kind { $($variant,)* }

        impl Kind {
            pub fn name(self) -> &'static str {
                match self { $(Kind::$variant => $name,)* }
            }

            /// The schema, as a self-contained JSON Schema document.
            pub fn schema(self) -> Value {
                let (source, component): (&str, Option<&str>) = match self {
                    $(Kind::$variant => (include_str!($source), $component),)*
                };
                schema_from(source, component)
            }

            fn validator(self) -> &'static jsonschema::Validator {
                match self {
                    $(Kind::$variant => {
                        static V: OnceLock<jsonschema::Validator> = OnceLock::new();
                        V.get_or_init(|| {
                            jsonschema::validator_for(&self.schema())
                                .expect("embedded schema compiles")
                        })
                    })*
                }
            }
        }
    };
}

kinds! {
    HookRequest = "hook-request", "../../../contracts/openapi/local-daemon-v1.yaml", Some("HookEvalRequest");
    HookResponse = "hook-response", "../../../contracts/openapi/local-daemon-v1.yaml", Some("HookEvalResponse");
    InjectRequest = "inject-request", "../../../contracts/openapi/local-daemon-v1.yaml", Some("PatternInjectRequest");
    OrgMcp = "org-mcp", "../../../contracts/openapi/local-daemon-v1.yaml", Some("OrgMcpResponse");
    OrgConfig = "org-config", "../../../contracts/schemas/org-config.schema.json", None;
    VerbResult = "verb-result", "../../../contracts/schemas/verb-result.schema.json", None;
    Error = "error", "../../../contracts/openapi/local-daemon-v1.yaml", Some("ErrorBody");
    Pack = "pack", "../../../contracts/schemas/mcli-pack.schema.json", None;
    Lock = "lock", "../../../contracts/schemas/mcli-lock.schema.json", None;
    Telemetry = "telemetry", "../../../contracts/schemas/telemetry-envelope.json", None;
    Manifest = "manifest", "../../../contracts/schemas/capability-manifest.json", None;
    Health = "health", "../../../contracts/schemas/component-health.json", None;
    Registry = "registry", "../../../contracts/schemas/concept-registry.json", None;
    RegistryIndex = "registry-index", "../../../contracts/openapi/registry-v1.yaml", Some("Index");
    Catalog = "catalog", "../../../contracts/openapi/mcp-forge-v1.yaml", Some("Catalog");
    TokenRequest = "token-request", "../../../contracts/openapi/mcp-forge-v1.yaml", Some("TokenRequest");
    Token = "token", "../../../contracts/openapi/mcp-forge-v1.yaml", Some("Token");
}

fn schema_from(source: &str, component: Option<&str>) -> Value {
    // The OpenAPI files are JSON below an optional comment line.
    let start = source.find('{').expect("embedded contract is JSON");
    let parsed: Value = serde_json::from_str(&source[start..]).expect("embedded contract is JSON");
    match component {
        None => parsed,
        Some(name) => json!({
            "$ref": format!("#/components/schemas/{name}"),
            "components": parsed["components"],
        }),
    }
}

/// Reads at most [`MAX_DOCUMENT_BYTES`] from a file.
pub fn read_limited(path: &Path) -> Result<Vec<u8>, McliError> {
    let io = |e: std::io::Error| McliError::new(ErrorCode::Io, format!("{}: {e}", path.display()));
    let file = std::fs::File::open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(McliError::new(
            ErrorCode::Path,
            format!("{}: not a regular file", path.display()),
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(McliError::new(
            ErrorCode::Path,
            format!(
                "{}: over the {MAX_DOCUMENT_BYTES} byte limit",
                path.display()
            ),
        ));
    }
    Ok(bytes)
}

/// Deepest bracket nesting outside strings. Runs before any parser allocates.
fn bracket_depth(bytes: &[u8]) -> usize {
    let (mut depth, mut max, mut quoted, mut escaped) = (0usize, 0usize, false, false);
    for &b in bytes {
        if quoted {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => quoted = true,
            b'{' | b'[' => {
                depth += 1;
                max = max.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

/// YAML cost grows with nesting before the parser's own limit applies, so bound
/// flow brackets and the indentation and dashes that open block levels. Quoting
/// is ignored, which only errs towards refusing.
fn yaml_too_deep(bytes: &[u8]) -> bool {
    let mut flow = 0usize;
    for &b in bytes {
        match b {
            b'{' | b'[' => flow += 1,
            b'}' | b']' => flow = flow.saturating_sub(1),
            _ => {}
        }
        if flow > MAX_DEPTH {
            return true;
        }
    }
    bytes.split(|&b| b == b'\n').any(|line| {
        line.iter()
            .take_while(|b| matches!(b, b' ' | b'-' | b'?' | b':'))
            .count()
            > 4 * MAX_DEPTH
    })
}

fn value_depth(v: &Value) -> usize {
    match v {
        Value::Array(a) => 1 + a.iter().map(value_depth).max().unwrap_or(0),
        Value::Object(o) => 1 + o.values().map(value_depth).max().unwrap_or(0),
        _ => 0,
    }
}

fn load(bytes: &[u8]) -> Result<Value, Fault> {
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(Fault::new(
            "",
            format!("over the {MAX_DOCUMENT_BYTES} byte limit"),
        ));
    }
    let too_deep = || Fault::new("", format!("over the depth limit of {MAX_DEPTH}"));
    let looks_like_json = matches!(
        bytes.iter().find(|b| !b.is_ascii_whitespace()),
        Some(b'{' | b'[')
    );
    let value: Value = if looks_like_json {
        if bracket_depth(bytes) > MAX_DEPTH {
            return Err(too_deep());
        }
        serde_json::from_slice(bytes).map_err(|e| Fault::new("", format!("not JSON: {e}")))?
    } else {
        if yaml_too_deep(bytes) {
            return Err(too_deep());
        }
        // serde_norway caps recursion and alias expansion itself.
        serde_norway::from_slice(bytes).map_err(|e| Fault::new("", format!("not YAML: {e}")))?
    };
    if value_depth(&value) > MAX_DEPTH {
        return Err(too_deep());
    }
    Ok(value)
}

/// Parses JSON or YAML and checks it against the schema and the rules a schema
/// cannot express. Returns the document, if it could be read, with every fault.
pub fn inspect(kind: Kind, bytes: &[u8]) -> (Option<Value>, Vec<Fault>) {
    let value = match load(bytes) {
        Ok(value) => value,
        Err(fault) => return (None, vec![fault]),
    };
    let mut faults: Vec<Fault> = kind
        .validator()
        .iter_errors(&value)
        .take(MAX_FAULTS)
        .map(|e| Fault::new(e.instance_path().to_string(), e.to_string()))
        .collect();
    if kind == Kind::Pack {
        faults.extend(crate::pack::check(&value));
    }
    (Some(value), faults)
}

/// The document, only if it has no faults.
pub fn parse(kind: Kind, bytes: &[u8]) -> Result<Value, Vec<Fault>> {
    match inspect(kind, bytes) {
        (Some(value), faults) if faults.is_empty() => Ok(value),
        (_, faults) => Err(faults),
    }
}

/// [`parse`], then into the Rust type.
pub fn decode<T: DeserializeOwned>(kind: Kind, bytes: &[u8]) -> Result<T, Vec<Fault>> {
    serde_json::from_value(parse(kind, bytes)?).map_err(|e| vec![Fault::new("", e.to_string())])
}
