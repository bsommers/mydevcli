//! 08-TC-17: a hostile organisation document is refused, within bounds.

use std::path::Path;

use mcli_config::{parse_org, MAX_ORG_BYTES};
use mcli_contracts::ServerTransport;
use serde_json::Value;

const HEAD: &str = "apiVersion: mcli/v1\nkind: OrgConfig\nsequence: 1\n";

fn digest() -> String {
    format!("sha256:{}", "ab".repeat(32))
}

fn server(id: &str, transport: &str) -> String {
    format!("{{id: {id:?}, transport: {transport}, tools: []}}")
}

fn http(url: &str) -> String {
    format!("{{http: {{url: {url:?}}}}}")
}

fn stdio(command: &str, rest: &str) -> String {
    format!("{{stdio: {{command: {command:?}{rest}}}}}")
}

fn servers(list: &[String]) -> String {
    format!("{HEAD}mcp: {{servers: [{}]}}\n", list.join(", "))
}

fn refused(text: &str) {
    assert!(parse_org(text.as_bytes()).is_err(), "{text:.300}");
}

fn fixtures(dir: &str) -> Vec<(String, Value)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/fixtures")
        .join(dir);
    let found: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_owned();
            name.starts_with("org-config.").then(|| {
                let bytes = std::fs::read(path).unwrap();
                (name, serde_json::from_slice(&bytes).unwrap())
            })
        })
        .collect();
    assert!(!found.is_empty());
    found
}

#[test]
fn the_contract_fixtures_are_judged_as_the_schema_judges_them() {
    for (name, document) in fixtures("valid") {
        let bytes = serde_json::to_vec(&document).unwrap();
        let org = parse_org(&bytes).unwrap_or_else(|why| panic!("{name}: {why}"));
        assert_eq!(org.sequence, 17);
        assert_eq!(org.layer.doc.tags, ["payments"]);
        assert_eq!(org.layer.doc.rules.len(), 1);
        assert_eq!(org.layer.doc.require_packs.len(), 1);
        assert_eq!(org.servers.len(), 2);
        assert!(matches!(
            org.servers[1].transport,
            ServerTransport::Stdio { .. }
        ));
    }
    for (name, fixture) in fixtures("invalid") {
        let bytes = serde_json::to_vec(&fixture["document"]).unwrap();
        assert!(parse_org(&bytes).is_err(), "{name}");
    }
}

#[test]
fn unknown_keys_values_and_shapes_are_refused() {
    let pack = "{name: a}";
    for body in [
        "extra: 1",
        "sequence: 2",
        "tags: [UPPER]",
        "tags: a",
        "rules: {a: {mode: audit}}",
        "rules: {a: {mode: {warn: null}}}",
        "rules: {a: {on_unavailable: ignore}}",
        "rules: {a: {bypassable: \"yes\"}}",
        "rules: {a: {severity: low}}",
        "rules: {a: [warn]}",
        "rules: {a: {}, a: {}}",
        "rules: {a: {mode: warn, mode: off}}",
        "rules: {\"../a\": {}}",
        &format!("require_packs: [{pack}, {pack}]"),
        "require_packs: [{name: a, min_version: latest}]",
        "require_packs: [{name: a, source: x}]",
        "require_packs: [a]",
        "mcp: {}",
        "mcp: {servers: [], token: s}",
    ] {
        refused(&format!("{HEAD}{body}\n"));
    }
    for text in [
        "",
        "[]",
        "apiVersion: mcli/v1\nkind: OrgConfig\n",
        "apiVersion: mcli/v1\nkind: OrgConfig\nsequence: 0\n",
        "apiVersion: mcli/v2\nkind: OrgConfig\nsequence: 1\n",
        "apiVersion: mcli/v1\nkind: Pack\nsequence: 1\n",
        &format!("{HEAD}---\n{HEAD}"),
    ] {
        refused(text);
    }
    assert!(parse_org(HEAD.as_bytes()).is_ok());
}

#[test]
fn unsafe_servers_are_refused() {
    let pinned = format!(", sha256: {:?}", digest());
    let good = server("org/a", &http("https://example.com/mcp"));
    assert!(parse_org(servers(std::slice::from_ref(&good)).as_bytes()).is_ok());
    for url in [
        "http://localhost:8/x",
        "http://127.0.0.1/x",
        "http://[::1]:8",
    ] {
        assert!(parse_org(servers(&[server("a", &http(url))]).as_bytes()).is_ok());
    }
    for url in [
        "http://example.com",
        "https://u:p@example.com",
        "https://@example.com",
        "ftp://example.com",
        "https://exa mple.com",
        " https://example.com",
        "https:example.com",
        "http://localhost.example.com",
        "file:///etc/passwd",
    ] {
        refused(&servers(&[server("a", &http(url))]));
    }
    for transport in [
        stdio("bin/x", &pinned),
        stdio("x", &pinned),
        stdio("/x", ""),
        stdio("/x", ", sha256: \"sha256:ab\""),
        stdio("/x", ", unpinned: true"),
        stdio("/x", &format!("{pinned}, env: {{}}")),
        format!("{{http: {{url: \"https://a.example\"}}, stdio: {{command: /x{pinned}}}}}"),
        "{}".into(),
    ] {
        refused(&servers(&[server("a", &transport)]));
    }
    let url = http("https://example.com");
    for id in [
        "mcli",
        "Mcli-x",
        "a__b",
        "_a",
        "a_",
        "a b",
        "a//b",
        &"a".repeat(65),
    ] {
        refused(&servers(&[server(id, &url)]));
    }
    // The same id, and two ids with one prefix.
    refused(&servers(&[good.clone(), good]));
    refused(&servers(&[server("a/b", &url), server("a.b", &url)]));

    let tool = format!("{{name: run, digest: {:?}}}", digest());
    let with = |tools: &str, rest: &str| {
        servers(&[format!(
            "{{id: a, transport: {url}, tools: [{tools}]{rest}}}"
        )])
    };
    assert!(parse_org(with(&tool, "").as_bytes()).is_ok());
    refused(&with(&format!("{tool}, {tool}"), ""));
    refused(&with("{name: run}", ""));
    refused(&with("{name: run, digest: x}", ""));
    refused(&with("", ", timeout_ms: 0"));
    refused(&with("", ", timeout_ms: 600001"));
    refused(&with("", ", max_output_bytes: 16777217"));
    refused(&servers(&[format!("{{id: a, transport: {url}}}")]));
}

#[test]
fn size_lists_and_aliases_are_bounded() {
    refused(&format!("{HEAD}#{}\n", "x".repeat(MAX_ORG_BYTES)));
    let many = |n: usize, f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<Vec<_>>().join(", ");
    let tags = many(257, &|i| format!("t{i}"));
    refused(&format!("{HEAD}tags: [{tags}]\n"));
    let rules = many(257, &|i| format!("r{i}: {{}}"));
    refused(&format!("{HEAD}rules: {{{rules}}}\n"));
    let packs = many(257, &|i| format!("{{name: p{i}}}"));
    refused(&format!("{HEAD}require_packs: [{packs}]\n"));
    let url = http("https://example.com");
    let list: Vec<_> = (0..65).map(|i| server(&format!("s{i}"), &url)).collect();
    refused(&servers(&list));

    // A small file whose aliases would add up to far more than a document may.
    let args = vec!["*big"; 64].join(", ");
    let big = "x".repeat(4096);
    let pinned = digest();
    let list: Vec<_> = (0..8)
        .map(|i| {
            let first = if i == 0 {
                format!("&big {big}, ")
            } else {
                String::new()
            };
            let rest = if i == 0 {
                vec!["*big"; 63].join(", ")
            } else {
                args.clone()
            };
            server(
                &format!("s{i}"),
                &stdio(
                    "/x",
                    &format!(", sha256: {pinned:?}, args: [{first}{rest}]"),
                ),
            )
        })
        .collect();
    let text = servers(&list);
    assert!(text.len() < 16 * 1024);
    refused(&text);

    // Nested aliases, in a known key and in an unknown one.
    let bomb = "a: &a [x, x, x, x, x, x, x, x]\nb: &b [*a, *a, *a, *a, *a, *a, *a, *a]\n";
    refused(&format!("{HEAD}{bomb}"));
    refused(&format!("{HEAD}tags: &t [*t]\n"));
}
