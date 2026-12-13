//! Stand-ins for the upstream services, serving the golden path fixture, with
//! switchable faults. Loopback only.

use std::net::{SocketAddr, TcpListener};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Request};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mcli_contracts::pb::mcli::mediation::v1::mediator_server::{Mediator, MediatorServer};
use mcli_contracts::pb::mcli::mediation::v1::{
    mediation_response, MediationRequest, MediationResponse,
};
use mcli_contracts::{parse, Kind};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

const PACK: &str = include_str!("../../../contracts/fixtures/golden/pack/mcli-pack.yaml");
const RESPONSE: &str = include_str!("../../../contracts/fixtures/golden/response.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Service {
    Mediator,
    Registry,
    McpForge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Fault {
    Normal,
    /// Answers correctly, late.
    Delay,
    /// HTTP 500, or gRPC `UNAVAILABLE`.
    Error,
    /// Claims success and sends bytes that do not decode.
    Malformed,
}

/// A running mock; dropping it stops it.
pub struct Running {
    pub addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    /// Blocks until the server ends, which only a failure causes.
    pub fn wait(mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Dropping the sender ends the server; in-flight requests are abandoned.
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Starts a mock on a free loopback port.
pub fn start(service: Service, fault: Fault, delay: Duration) -> std::io::Result<Running> {
    start_on(([127, 0, 0, 1], 0).into(), service, fault, delay)
}

pub fn start_on(
    listen: SocketAddr,
    service: Service,
    fault: Fault,
    delay: Duration,
) -> std::io::Result<Running> {
    if !listen.ip().is_loopback() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "mocks listen on loopback only",
        ));
    }
    let listener = TcpListener::bind(listen)?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stop, stopped) = oneshot::channel::<()>();
    let router = router(service, fault, delay);
    let thread = std::thread::spawn(move || {
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("bound listener");
            tokio::select! {
                served = axum::serve(listener, router) => {
                    if let Err(e) = served {
                        eprintln!("mock server failed: {e}");
                    }
                }
                _ = stopped => {}
            }
        });
    });
    Ok(Running {
        addr,
        stop: Some(stop),
        thread: Some(thread),
    })
}

fn router(service: Service, fault: Fault, delay: Duration) -> Router {
    let routes = match service {
        Service::Registry => registry(),
        Service::McpForge => mcp_forge(),
        Service::Mediator => {
            tonic::service::Routes::new(MediatorServer::new(Golden { fault })).into_axum_router()
        }
    };
    let grpc = service == Service::Mediator;
    routes.layer(middleware::from_fn(
        move |request: Request, next: Next| async move {
            match fault {
                Fault::Delay => tokio::time::sleep(delay).await,
                Fault::Error if !grpc => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(error("mock_error", "injected failure")),
                    )
                        .into_response();
                }
                Fault::Malformed => return malformed(grpc),
                _ => {}
            }
            next.run(request).await
        },
    ))
}

fn malformed(grpc: bool) -> Response {
    // A gRPC frame announcing 4 GiB and delivering three bytes, or cut-off JSON.
    let (kind, body): (&str, &[u8]) = if grpc {
        ("application/grpc", &[0, 0xff, 0xff, 0xff, 0xff, 1, 2, 3])
    } else {
        ("application/json", br#"{"packs":["#)
    };
    ([(header::CONTENT_TYPE, kind)], Body::from(body)).into_response()
}

fn error(code: &str, message: &str) -> Value {
    json!({"error": {"code": code, "message": message}})
}

fn digest(bytes: &[u8]) -> String {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

fn registry() -> Router {
    Router::new()
        .route(
            "/v1/index",
            get(|| async {
                Json(
                    json!({"packs": [{"name": "golden/appsec", "version": "1.0.0",
                    "class": "security", "digest": digest(PACK.as_bytes())}]}),
                )
            }),
        )
        .route(
            "/v1/blobs/{digest}",
            get(|Path(wanted): Path<String>| async move {
                if wanted == digest(PACK.as_bytes()) {
                    PACK.into_response()
                } else {
                    (
                        StatusCode::NOT_FOUND,
                        Json(error("not_found", "no such blob")),
                    )
                        .into_response()
                }
            }),
        )
        // Accepts and forgets; publishing rules are plan 18's.
        .route("/v1/packs", post(|| async { StatusCode::CREATED }))
}

fn mcp_forge() -> Router {
    Router::new()
        .route(
            "/v1/catalog",
            get(|| async {
                let schema = tool_schema().to_string();
                let hex = digest(schema.as_bytes()).replace("sha256:", "");
                Json(
                    json!({"servers": [{"id": "golden/tools", "version": "1.0.0",
                    "transport": "mcp_http", "lifecycle_status": "active",
                    "tools": [{"name": "find_pattern", "schema_sha256": hex}]}]}),
                )
            }),
        )
        .route(
            "/v1/tokens",
            post(|body: axum::body::Bytes| async move {
                if parse(Kind::TokenRequest, &body).is_err() {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(error("invalid", "server_id is required")),
                    )
                        .into_response();
                }
                Json(json!({"access_token": "mock-token-not-a-secret",
                    "expires_in": 3600, "scope": "golden/tools"}))
                .into_response()
            }),
        )
        .route(
            "/mcp",
            post(|Json(call): Json<Value>| async move { Json(mcp(&call)) }),
        )
}

fn tool_schema() -> Value {
    json!({"type": "object", "properties": {"intent": {"type": "string"}}})
}

fn mcp(call: &Value) -> Value {
    let result = match call["method"].as_str() {
        Some("initialize") => json!({"protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "mock-mcp-forge", "version": "1.0.0"}}),
        Some("tools/list") => json!({"tools": [{"name": "find_pattern",
            "description": "Find an approved pattern", "inputSchema": tool_schema()}]}),
        Some("tools/call") => json!({"content": [{"type": "text", "text": "db/find-by-id"}]}),
        _ => {
            return json!({"jsonrpc": "2.0", "id": call["id"],
                "error": {"code": -32601, "message": "method not found"}})
        }
    };
    json!({"jsonrpc": "2.0", "id": call["id"], "result": result})
}

struct Golden {
    fault: Fault,
}

#[tonic::async_trait]
impl Mediator for Golden {
    async fn mediate(
        &self,
        _: tonic::Request<MediationRequest>,
    ) -> Result<tonic::Response<MediationResponse>, tonic::Status> {
        if self.fault == Fault::Error {
            return Err(tonic::Status::unavailable("injected failure"));
        }
        let golden: Value =
            serde_json::from_str(RESPONSE).map_err(|e| tonic::Status::internal(e.to_string()))?;
        let diff = golden["patch"]["unified_diff"].as_str().unwrap_or_default();
        Ok(tonic::Response::new(MediationResponse {
            decision: mediation_response::Decision::Patch.into(),
            reason: "golden path".into(),
            patch_payload: diff.as_bytes().to_vec(),
            remediation_pattern_id: String::new(),
            attestation_id: "golden-attestation".into(),
        }))
    }
}
