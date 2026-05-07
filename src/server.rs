use axum::{
    body::Body,
    extract::{Request, State, Json, Query},
    http::StatusCode,
    response::{IntoResponse, Response, sse::{Event, Sse}},
    routing::{get, post},
    Router,
};
use reqwest::Client;
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use std::collections::HashMap;
use http_body_util::BodyExt;
use std::time::Duration;
use uuid::Uuid;
use serde_json::Value;

use crate::config::Config;
use crate::router::RouterState;
use crate::types::{ChatRequest, EmbeddingRequest};
use crate::audit::writer::AuditWriter;
use crate::audit::entry::EntryType;
use crate::mcp::ToolRegistry;
use crate::gates::{GatePipeline, GateContext, GateDecision};

pub struct McpSession {
    pub sender: mpsc::Sender<Result<Event, std::convert::Infallible>>,
}

pub struct AppState {
    pub config: Config,
    pub router: Arc<RouterState>,
    pub audit_writer: Arc<AuditWriter>,
    pub tool_registry: Arc<ToolRegistry>,
    pub gate_pipeline: Arc<GatePipeline>,
    pub mcp_sessions: RwLock<HashMap<String, McpSession>>,
}

pub fn create_router(config: Config) -> Router {
    let client = Client::builder()
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .unwrap();

    let router_state = Arc::new(RouterState::new(&config, client.clone()));
    RouterState::start_health_checks(router_state.clone());

    let signing_key = if let Some(key_path) = &config.server.signing_key {
        if std::path::Path::new(key_path).exists() {
            let key_bytes = std::fs::read(key_path).expect("Failed to read signing key");
            let mut bytes = [0u8; 32];
            bytes.copy_from_slice(&key_bytes[..32]);
            Some(ed25519_dalek::SigningKey::from_bytes(&bytes))
        } else {
            None
        }
    } else {
        None
    };

    let audit_writer = Arc::new(
        AuditWriter::new(&config.server.audit_log, signing_key)
            .expect("Failed to initialize audit logger")
    );

    let tool_registry = Arc::new(ToolRegistry::new(config.mcp_servers.clone(), client.clone()));
    let gate_pipeline = Arc::new(GatePipeline::new(&config, router_state.clone()));

    let tr_clone = tool_registry.clone();
    tokio::spawn(async move {
        tr_clone.refresh().await;
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            tr_clone.refresh().await;
        }
    });

    let state = Arc::new(AppState {
        config,
        router: router_state,
        audit_writer,
        tool_registry,
        gate_pipeline,
        mcp_sessions: RwLock::new(HashMap::new()),
    });

    Router::new()
        .route("/health", get(health_check))
        .route("/v1/chat/completions", post(proxy_handler))
        .route("/v1/embeddings", post(proxy_handler))
        .route("/v1/models", get(models_handler))
        .route("/mcp/sse", get(mcp_sse_handler))
        .route("/mcp/messages", post(mcp_messages_handler))
        .route("/metrics", get(crate::metrics::metrics_handler))
        .with_state(state)
}

async fn health_check(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let backends = state.router.load_balancer.get_backends();
    let status = if backends.iter().any(|b| b.is_available()) {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    
    (status, "OK")
}

async fn models_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let data: Vec<Value> = state.config.backends
        .iter()
        .filter_map(|backend| backend.model.as_ref().map(|model| {
            serde_json::json!({
                "id": model,
                "object": "model",
                "created": 0,
                "owned_by": backend.name,
            })
        }))
        .collect();

    Json(serde_json::json!({
        "object": "list",
        "data": data,
    }))
}

async fn mcp_sse_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let session_id = Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::channel(100);

    state.mcp_sessions.write().await.insert(session_id.clone(), McpSession { sender: tx.clone() });

    let endpoint_url = format!("/mcp/messages?session_id={}", session_id);
    let event = Event::default()
        .event("endpoint")
        .data(endpoint_url);
    
    let _ = tx.send(Ok(event)).await;

    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
    Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::new())
}

#[derive(serde::Deserialize)]
struct McpMessageQuery {
    session_id: String,
}

async fn mcp_messages_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<McpMessageQuery>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let session_id = query.session_id;
    let sender = {
        let sessions = state.mcp_sessions.read().await;
        if let Some(sess) = sessions.get(&session_id) {
            sess.sender.clone()
        } else {
            return (StatusCode::BAD_REQUEST, "Invalid session_id").into_response();
        }
    };

    if let Some(method) = payload.get("method").and_then(|m| m.as_str()) {
        let id = payload.get("id").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": {
                            "tools": {}
                        },
                        "serverInfo": {
                            "name": "rivet-gateway",
                            "version": "0.1.0"
                        }
                    }
                });
                let event = Event::default().event("message").data(response.to_string());
                let _ = sender.send(Ok(event)).await;
            }
            "notifications/initialized" => {}
            "tools/list" => {
                let tools = state.tool_registry.get_all_tools().await;
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": tools
                    }
                });
                let event = Event::default().event("message").data(response.to_string());
                let _ = sender.send(Ok(event)).await;
            }
            "tools/call" => {
                if let Some(params) = payload.get("params") {
                    if let Some(name) = params.get("name").and_then(|n| n.as_str()) {
                        let arguments = params.get("arguments").cloned().unwrap_or_else(|| serde_json::json!({}));
                        
                        let audit_id = Uuid::new_v4();
                        let call_entry = state.audit_writer.get_hasher().create_entry(
                            audit_id,
                            EntryType::ToolCall,
                            serde_json::to_string(&payload).unwrap().as_bytes(),
                            state.audit_writer.get_last_hash(),
                        );
                        let _ = state.audit_writer.append(call_entry);

                        match crate::mcp::proxy::execute_tool(&state.tool_registry, &state.router.http_client, name, arguments).await {
                            Ok(result) => {
                                let res_entry = state.audit_writer.get_hasher().create_entry(
                                    audit_id,
                                    EntryType::ToolResult,
                                    serde_json::to_string(&result).unwrap().as_bytes(),
                                    state.audit_writer.get_last_hash(),
                                );
                                let _ = state.audit_writer.append(res_entry);

                                let response = serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": result
                                });
                                let event = Event::default().event("message").data(response.to_string());
                                let _ = sender.send(Ok(event)).await;
                            }
                            Err(e) => {
                                let response = serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32603,
                                        "message": e
                                    }
                                });
                                let event = Event::default().event("message").data(response.to_string());
                                let _ = sender.send(Ok(event)).await;
                            }
                        }
                    }
                }
            }
            _ => {
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": "Method not found"
                    }
                });
                let event = Event::default().event("message").data(response.to_string());
                let _ = sender.send(Ok(event)).await;
            }
        }
    }

    (StatusCode::ACCEPTED, "Accepted").into_response()
}

async fn proxy_handler(
    State(state): State<Arc<AppState>>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let start_time = std::time::Instant::now();
    let session_id = Uuid::new_v4();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or_default().to_string();
    
    let method = req.method().clone();
    let original_headers = req.headers().clone();
    
    let body_bytes = req.into_body().collect().await.map_err(|_| StatusCode::BAD_REQUEST)?.to_bytes();
    
    let request_entry = state.audit_writer.get_hasher().create_entry(
        session_id,
        EntryType::Request,
        &body_bytes,
        state.audit_writer.get_last_hash(),
    );
    let _ = state.audit_writer.append(request_entry);
    
    let mut requested_model = None;
    let mut is_streaming = false;
    let mut parsed_request = None;

    if path.ends_with("/chat/completions") {
        if let Ok(chat_req) = serde_json::from_slice::<ChatRequest>(&body_bytes) {
            requested_model = Some(chat_req.model.clone());
            is_streaming = chat_req.stream;
            parsed_request = Some(chat_req);
        }
    } else if path.ends_with("/embeddings") {
        if let Ok(embed_req) = serde_json::from_slice::<EmbeddingRequest>(&body_bytes) {
            requested_model = Some(embed_req.model.clone());
        }
    }
    
    let mut retries = 0;
    let max_retries = 3;
    let mut backoff = Duration::from_millis(100);

    loop {
        let backend = match state.router.load_balancer.next_backend(requested_model.as_deref()) {
            Some(b) => b,
            None => {
                let error_entry = state.audit_writer.get_hasher().create_entry(
                    session_id,
                    EntryType::BackendError,
                    b"No backends available",
                    state.audit_writer.get_last_hash(),
                );
                let _ = state.audit_writer.append(error_entry);
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
        };
        
        let mut url = backend.config.url.clone();
        if url.ends_with("/v1") {
            url = url.trim_end_matches("/v1").to_string();
        }
        
        let path_and_query = if query.is_empty() {
            path.clone()
        } else {
            format!("{}?{}", path, query)
        };
        
        let target_url = format!("{}{}", url, path_and_query);
        
        let mut headers = original_headers.clone();
        headers.remove(axum::http::header::HOST);
        
        if let Some(env_var) = &backend.config.api_key_env {
            if let Ok(key) = std::env::var(env_var) {
                headers.insert(
                    axum::http::header::AUTHORIZATION,
                    axum::http::HeaderValue::from_str(&format!("Bearer {}", key)).unwrap(),
                );
            }
        }

        let reqwest_request = state.router.http_client
            .request(method.clone(), target_url)
            .headers(headers)
            .body(body_bytes.clone())
            .build()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

        match state.router.http_client.execute(reqwest_request).await {
            Ok(resp) if resp.status().is_server_error() => {
                backend.record_failure();
                let error_entry = state.audit_writer.get_hasher().create_entry(
                    session_id,
                    EntryType::BackendError,
                    format!("Backend error: {}", resp.status()).as_bytes(),
                    state.audit_writer.get_last_hash(),
                );
                let _ = state.audit_writer.append(error_entry);

                if retries >= max_retries {
                    return construct_response(resp, session_id, state.clone(), is_streaming, parsed_request.clone(), start_time).await;
                }
            }
            Ok(resp) => {
                backend.record_success();
                return construct_response(resp, session_id, state.clone(), is_streaming, parsed_request.clone(), start_time).await;
            }
            Err(e) => {
                backend.record_failure();
                let error_entry = state.audit_writer.get_hasher().create_entry(
                    session_id,
                    EntryType::BackendError,
                    e.to_string().as_bytes(),
                    state.audit_writer.get_last_hash(),
                );
                let _ = state.audit_writer.append(error_entry);

                if retries >= max_retries {
                    return Err(StatusCode::BAD_GATEWAY);
                }
            }
        }

        retries += 1;
        tokio::time::sleep(backoff).await;
        backoff *= 2;
    }
}

async fn construct_response(
    reqwest_response: reqwest::Response, 
    session_id: Uuid, 
    state: Arc<AppState>,
    is_streaming: bool,
    parsed_request: Option<ChatRequest>,
    start_time: std::time::Instant
) -> Result<Response, StatusCode> {
    let mut response_builder = Response::builder()
        .status(reqwest_response.status());

    for (name, value) in reqwest_response.headers() {
        // Do not copy Transfer-Encoding or Content-Length, since we may modify the body
        if name != reqwest::header::TRANSFER_ENCODING && name != reqwest::header::CONTENT_LENGTH {
            response_builder = response_builder.header(name, value);
        }
    }

    if is_streaming {
        // Stream passthrough
        let response_entry = state.audit_writer.get_hasher().create_entry(
            session_id,
            EntryType::Response,
            b"Stream response started", 
            state.audit_writer.get_last_hash(),
        );
        let _ = state.audit_writer.append(response_entry);
        
        // Post-hoc latency check could be done via a wrapper on the stream, but simplified here
        let body = Body::from_stream(reqwest_response.bytes_stream());
        response_builder.body(body).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    } else {
        // Non-streaming: buffer the body, run gates, then return
        let resp_bytes = reqwest_response.bytes().await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?.to_vec();
        
        let latency_ms = start_time.elapsed().as_millis() as u64;

        let ctx = GateContext {
            session_id,
            request: parsed_request,
            response: None, // We don't parse the response for MVP to save time
            response_body: resp_bytes.clone(),
            tools_used: vec![], // Assume no tools for MVP gates
            latency_ms,
        };

        let mut final_bytes = resp_bytes.clone();
        
        if let Some(decision) = state.gate_pipeline.run_gates(&ctx).await {
            let decision_entry = state.audit_writer.get_hasher().create_entry(
                session_id,
                EntryType::GateDecision,
                format!("{:?}", decision).as_bytes(),
                state.audit_writer.get_last_hash(),
            );
            let _ = state.audit_writer.append(decision_entry);

            match decision {
                GateDecision::Block { reason } => {
                    return Ok((StatusCode::FORBIDDEN, reason).into_response());
                }
                GateDecision::Redact { redacted_response, .. } => {
                    final_bytes = redacted_response;
                }
                _ => {} // Flag or allow, continue
            }
        }

        let response_entry = state.audit_writer.get_hasher().create_entry(
            session_id,
            EntryType::Response,
            &final_bytes,
            state.audit_writer.get_last_hash(),
        );
        let _ = state.audit_writer.append(response_entry);

        response_builder.body(Body::from(final_bytes)).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
}
