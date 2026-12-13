//! 02-TC-08: every mock in every fault mode, serving the golden path fixture.

use std::time::{Duration, Instant};

use mcli_contracts::pb::mcli::mediation::v1::mediator_client::MediatorClient;
use mcli_contracts::pb::mcli::mediation::v1::MediationRequest;
use mcli_contracts::{mediation_decision, parse, Kind};
use mcli_mocks::{start, Fault, Service};
use serde_json::{json, Value};

const DELAY: Duration = Duration::from_millis(200);
const GOLDEN_PACK: &str = include_str!("../../contracts/fixtures/golden/pack/mcli-pack.yaml");

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into()
}

fn get(url: &str) -> (u16, Vec<u8>) {
    let mut r = agent().get(url).call().unwrap();
    (r.status().as_u16(), r.body_mut().read_to_vec().unwrap())
}

fn post(url: &str, body: Value) -> (u16, Value) {
    let mut r = agent()
        .post(url)
        .header("content-type", "application/json")
        .send(body.to_string())
        .unwrap();
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

#[test]
fn registry_serves_the_golden_pack() {
    let mock = start(Service::Registry, Fault::Normal, DELAY).unwrap();
    let base = format!("http://{}", mock.addr);
    let (status, index) = get(&format!("{base}/v1/index"));
    assert_eq!(status, 200);
    let index = parse(Kind::RegistryIndex, &index).unwrap();
    let digest = index["packs"][0]["digest"].as_str().unwrap();
    let (status, blob) = get(&format!("{base}/v1/blobs/{digest}"));
    assert_eq!((status, blob.as_slice()), (200, GOLDEN_PACK.as_bytes()));
    parse(Kind::Pack, &blob).unwrap();
    assert_eq!(get(&format!("{base}/v1/blobs/sha256:00")).0, 404);
}

#[test]
fn forge_serves_catalog_tokens_and_mcp() {
    let mock = start(Service::McpForge, Fault::Normal, DELAY).unwrap();
    let base = format!("http://{}", mock.addr);
    let (status, catalog) = get(&format!("{base}/v1/catalog"));
    assert_eq!(status, 200);
    parse(Kind::Catalog, &catalog).unwrap();
    let (status, token) = post(
        &format!("{base}/v1/tokens"),
        json!({"server_id":"golden/tools"}),
    );
    assert_eq!(status, 200);
    parse(Kind::Token, token.to_string().as_bytes()).unwrap();
    assert_eq!(post(&format!("{base}/v1/tokens"), json!({})).0, 400);
    let call = |method: &str| {
        post(
            &format!("{base}/mcp"),
            json!({"jsonrpc":"2.0","id":1,"method":method}),
        )
        .1
    };
    assert!(call("initialize")["result"]["protocolVersion"].is_string());
    assert_eq!(
        call("tools/list")["result"]["tools"][0]["name"],
        "find_pattern"
    );
    assert_eq!(call("nope")["error"]["code"], -32601);
}

#[test]
fn http_fault_modes_behave_as_flagged() {
    for (service, path) in [
        (Service::Registry, "/v1/index"),
        (Service::McpForge, "/v1/catalog"),
    ] {
        let run = |fault| {
            let mock = start(service, fault, DELAY).unwrap();
            let started = Instant::now();
            let (status, body) = get(&format!("http://{}{path}", mock.addr));
            (status, body, started.elapsed())
        };
        let (status, _, took) = run(Fault::Delay);
        assert_eq!(status, 200);
        assert!(took >= DELAY, "{took:?}");
        let (status, body, _) = run(Fault::Error);
        assert_eq!(status, 500);
        parse(Kind::Error, &body).unwrap();
        let (status, body, _) = run(Fault::Malformed);
        assert_eq!(status, 200);
        assert!(serde_json::from_slice::<Value>(&body).is_err());
    }
}

#[tokio::test]
async fn mediator_fault_modes_behave_as_flagged() {
    let ask = |fault| async move {
        let mock = start(Service::Mediator, fault, DELAY).unwrap();
        let mut client = MediatorClient::connect(format!("http://{}", mock.addr))
            .await
            .unwrap();
        let started = Instant::now();
        let reply = client.mediate(MediationRequest::default()).await;
        (reply.map(tonic::Response::into_inner), started.elapsed())
    };
    let (reply, _) = ask(Fault::Normal).await;
    let reply = reply.unwrap();
    assert_eq!(
        mediation_decision(reply.decision),
        mcli_core::Decision::Patch
    );
    assert!(reply.patch_payload.starts_with(b"--- a/src/users.ts"));
    let (reply, took) = ask(Fault::Delay).await;
    assert!(reply.is_ok() && took >= DELAY, "{took:?}");
    let (reply, _) = ask(Fault::Error).await;
    assert_eq!(reply.unwrap_err().code(), tonic::Code::Unavailable);
    let (reply, _) = ask(Fault::Malformed).await;
    assert!(reply.is_err());
}

#[test]
fn non_loopback_listen_is_refused() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_mcli-mock"))
        .args(["registry", "--listen", "0.0.0.0:0"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
