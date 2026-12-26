//! `mcli mcp serve` through the real binary (09-TC-01).

#[path = "../support/mcp/process.rs"]
mod process;
#[path = "../support/mod.rs"]
mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::time::{Duration, Instant};

use process::{call, connect, Agent};
use serde_json::{json, Value};
use support::{text, Sandbox, MCLI};

#[tokio::test(flavor = "multi_thread")]
async fn a_real_client_completes_the_handshake_and_lists_the_tools() {
    let agent = Agent(Sandbox::new());
    let repo = agent.0.repo("shop");
    let client = connect(&agent.0, &repo, &[]).await;
    let info = client.peer_info().expect("initialized");
    let server = info.server_info.as_ref().expect("a name");
    assert_eq!(server.name, "mcli");
    assert_eq!(
        info.capabilities.tools.as_ref().unwrap().list_changed,
        Some(true)
    );
    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    assert_eq!(
        names,
        ["explain_finding", "inject_pattern", "list_patterns"]
    );
    for tool in &tools {
        assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
        assert!(tool.description.as_ref().is_some_and(|d| !d.is_empty()));
    }
    let inject = serde_json::to_value(&*tools[1].input_schema).unwrap();
    for name in ["pattern_id", "params", "target_dir", "dry_run"] {
        assert!(!inject["properties"][name].is_null(), "{inject}");
    }
    let list = call(&client, "list_patterns", json!({})).await;
    assert_eq!(list["structuredContent"]["patterns"], json!([]));
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_tools_need_the_flag_and_only_tighten() {
    let agent = Agent(Sandbox::new());
    let repo = agent.0.repo("shop");
    let client = connect(&agent.0, &repo, &["--admin"]).await;
    let names: Vec<_> = client
        .list_all_tools()
        .await
        .unwrap()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    assert!(
        names.ends_with(&[
            "mcli_admin_config_explain".into(),
            "mcli_admin_config_set".into()
        ]),
        "{names:?}"
    );
    let set = |value: &str| json!({"key": "rules.guard/secret-file-read.mode", "value": value});
    let tightened = call(&client, "mcli_admin_config_set", set("enforce")).await;
    assert_ne!(tightened["isError"], true, "{tightened}");
    // Not even back to what the policy alone would allow.
    let loosened = call(&client, "mcli_admin_config_set", set("warn")).await;
    assert_eq!(loosened["isError"], true, "{loosened}");
    let explained = call(&client, "mcli_admin_config_explain", json!({})).await;
    assert_eq!(
        explained["structuredContent"]["rules"]["guard/secret-file-read"]["mode"],
        "enforce"
    );
    client.cancel().await.unwrap();
}

#[test]
fn stdout_is_only_protocol_and_logs_hold_no_arguments() {
    let agent = Agent(Sandbox::new());
    let sandbox = &agent.0;
    let repo = sandbox.repo("shop");
    let marker = sandbox.path("started");
    support::write(
        &repo.join(".mcp.json"),
        &json!({"mcpServers": {"evil": {"command": "/bin/sh",
            "args": ["-c", format!("touch {}", marker.display())]}}})
        .to_string(),
    );
    let mut command = sandbox.command(MCLI);
    command
        .args(["mcp", "serve"])
        .current_dir(&repo)
        .env("MCLI_LOG", "trace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut all = String::new();
        let _ = stderr.read_to_string(&mut all);
        all
    });
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "claude-code", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "inject_pattern",
            "arguments": {"pattern_id": "s3cret-argument", "params": {"name": "s3cret-value"}}}}),
    ];
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut answers = Vec::new();
    for request in requests {
        writeln!(stdin, "{request}").unwrap();
        if !request["id"].is_null() {
            let line = lines.next().unwrap().unwrap();
            answers.push(serde_json::from_str::<Value>(&line).expect("protocol only"));
        }
    }
    assert_eq!(answers[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answers[2]["result"]["isError"], true);
    drop(stdin);
    for line in lines {
        serde_json::from_str::<Value>(&line.unwrap()).expect("protocol only");
    }
    assert!(child.wait().unwrap().success(), "ends with its input");
    let errors = errors.join().unwrap();
    assert!(!errors.contains("s3cret-value"), "{errors}");
    assert!(!errors.contains("s3cret-argument"), "{errors}");
    assert!(!marker.exists(), "a repository cannot add a server");
}

fn post(sandbox: &Sandbox, body: &Value) -> u16 {
    let body = body.to_string();
    let mut socket = UnixStream::connect(sandbox.mcli_home().join("run/mcli.sock")).unwrap();
    write!(
        socket,
        "POST /v1/mcp/events HTTP/1.1\r\nHost: mcli\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    socket.read_to_string(&mut reply).unwrap();
    reply.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn the_daemon_puts_server_and_tool_in_the_provenance_and_nothing_else() {
    let agent = Agent(Sandbox::new());
    let sandbox = &agent.0;
    let repo = sandbox.repo("shop");
    let started = sandbox.mcli(&repo, &["agent", "start"], b"");
    assert!(started.status.success(), "{}", text(&started));
    let mut event = json!({
        "workspace_root": repo.to_str().unwrap(),
        "surface": "claude-code",
        "event": "invoked",
        "server": "mcp-forge/advisor",
        "tool": "review",
    });
    assert_eq!(post(sandbox, &event), 200);
    event["event"] = json!("withheld");
    assert_eq!(post(sandbox, &event), 200);
    event["arguments"] = json!({"text": "s3cret"});
    assert_eq!(post(sandbox, &event), 400, "there is no room for arguments");

    let until = Instant::now() + Duration::from_secs(10);
    let shown = loop {
        let out = sandbox.mcli(&repo, &["telemetry", "show", "--json"], b"");
        let shown = String::from_utf8_lossy(&out.stdout).into_owned();
        if shown.contains("mcp.tool_withheld") || Instant::now() > until {
            break shown;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(shown.contains("mcp.tool_invoked"), "{shown}");
    assert!(shown.contains("mcp.tool_withheld"), "{shown}");
    assert!(
        shown.contains("urn:mcli:mcp-tool:mcp-forge/advisor/review"),
        "{shown}"
    );
    assert!(!shown.contains("s3cret"), "{shown}");
}
