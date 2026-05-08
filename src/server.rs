use axum::{
    body::Body,
    extract::{Json, Query, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{
        sse::{Event, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Router,
};
use governor::{
    clock::DefaultClock,
    state::{InMemoryState, NotKeyed},
    RateLimiter,
};
use http_body_util::BodyExt;
use reqwest::Client;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;

use crate::audit::entry::EntryType;
use crate::audit::writer::AuditWriter;
use crate::config::Config;
use crate::gates::{GateContext, GateDecision, GatePipeline};
use crate::mcp::McpRegistry;
use crate::router::RouterState;
use crate::types::{ChatRequest, EmbeddingRequest};

use arc_swap::ArcSwap;

pub struct McpSession {
    pub sender: mpsc::Sender<Result<Event, std::convert::Infallible>>,
}

pub struct AppState {
    // We use ArcSwap for configuration to enable zero-downtime hot-reloads.
    // Unlike RwLock, ArcSwap is optimized for read-heavy workloads and eliminates
    // reader contention entirely on the hot proxy path, preventing latency spikes.
    pub config: Arc<ArcSwap<Config>>,
    pub router: Arc<RouterState>,
    pub audit_writer: Arc<AuditWriter>,
    pub tool_registry: Arc<McpRegistry>,
    pub gate_pipeline: Arc<GatePipeline>,
    
    // We use tokio::sync::RwLock for session tracking because connections and 
    // disconnections are relatively infrequent compared to active message routing.
    pub mcp_sessions: RwLock<HashMap<String, McpSession>>,
    
    // Moka is an extremely fast, concurrent cache. We use it directly as it handles
    // its own internal sharding and lock-free concurrency.
    pub cache: Option<moka::future::Cache<u64, bytes::Bytes>>,
    
    // Governor provides a lock-free token bucket implementation.
    // Using an Arc here allows all request handlers to cleanly share the same
    // rate limiter state without mutex contention.
    pub rate_limiter: Option<Arc<RateLimiter<NotKeyed, InMemoryState, DefaultClock>>>,
}

pub fn create_router(config: Arc<ArcSwap<Config>>) -> Router {
    let current_config = config.load();
        let client = Client::builder()
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_default();

    let router_state = Arc::new(RouterState::new(&current_config, client.clone()));
    RouterState::start_health_checks(router_state.clone());

    let signing_key = if let Some(key_path) = &current_config.server.signing_key {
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
        AuditWriter::new(&current_config.server.audit_log, signing_key)
            .expect("Failed to initialize audit logger"),
    );

    let tool_registry = Arc::new(McpRegistry::new(
        current_config.mcp_servers.clone(),
        client.clone(),
    ));
    let gate_pipeline = Arc::new(GatePipeline::new(&current_config, router_state.clone()));

    let tr_clone = tool_registry.clone();
    tokio::spawn(async move {
        tr_clone.refresh().await;
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            tr_clone.refresh().await;
        }
    });

    let cache = current_config.cache.as_ref().and_then(|c| {
        if c.enabled {
            Some(
                moka::future::Cache::builder()
                    .max_capacity(c.max_capacity)
                    .build(),
            )
        } else {
            None
        }
    });

    let rate_limiter = current_config.rate_limit.as_ref().and_then(|rl| {
        std::num::NonZeroU32::new(rl.requests_per_minute).map(|rpm| {
            let quota = governor::Quota::per_minute(rpm);
            Arc::new(RateLimiter::direct(quota))
        })
    });

    let state = Arc::new(AppState {
        config,
        router: router_state,
        audit_writer,
        tool_registry,
        gate_pipeline,
        mcp_sessions: RwLock::new(HashMap::new()),
        cache,
        rate_limiter,
    });

    let auth_routes = Router::new()
        .route("/v1/chat/completions", post(proxy_handler))
        .route("/v1/embeddings", post(proxy_handler))
        .route("/v1/models", get(models_handler))
        .route("/mcp/sse", get(mcp_sse_handler))
        .route("/mcp/messages", post(mcp_messages_handler))
        .route("/tools", get(get_tools))
        .route("/tools/call", post(call_tool))
        .route("/resources", get(get_resources))
        .route("/resources/read", post(read_resource_handler))
        .route("/prompts", get(get_prompts))
        .route("/prompts/get", post(get_prompt_handler))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            rate_limit_middleware,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    Router::new()
        .route("/health", get(health_check))
        .route("/metrics", get(crate::metrics::metrics_handler))
        .merge(auth_routes)
        .with_state(state)
}

async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let current_config = state.config.load();
    let api_keys = &current_config.server.api_keys;
    if api_keys.is_empty() {
        return Ok(next.run(req).await);
    }

    if let Some(auth_header) = req.headers().get(axum::http::header::AUTHORIZATION) {
        if let Ok(auth_str) = auth_header.to_str() {
            if let Some(token) = auth_str.strip_prefix("Bearer ") {
                if api_keys.contains(&token.to_string()) {
                    return Ok(next.run(req).await);
                }
            }
        }
    }

    Err(StatusCode::UNAUTHORIZED)
}

async fn rate_limit_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    if let Some(rate_limiter) = &state.rate_limiter {
        if rate_limiter.check().is_err() {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
    }
    Ok(next.run(req).await)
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
    let current_config = state.config.load();
    let data: Vec<Value> = current_config
        .backends
        .iter()
        .flat_map(|backend| {
            backend.models.iter().map(move |model| {
                serde_json::json!({
                    "id": model,
                    "object": "model",
                    "created": 0,
                    "owned_by": backend.name,
                })
            })
        })
        .collect();

    Json(serde_json::json!({
        "object": "list",
        "data": data,
    }))
}

async fn get_tools(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let tools = state.tool_registry.get_all_tools().await;
    Json(tools)
}

async fn get_resources(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let resources = state.tool_registry.get_all_resources().await;
    Json(resources)
}

async fn get_prompts(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let prompts = state.tool_registry.get_all_prompts().await;
    Json(prompts)
}

#[derive(serde::Deserialize, serde::Serialize)]
struct ToolCallRequest {
    name: String,
    arguments: Value,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct ResourceReadRequest {
    uri: String,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct PromptGetRequest {
    name: String,
    arguments: Option<Value>,
}

#[tracing::instrument(skip(state, payload))]
async fn call_tool(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ToolCallRequest>,
) -> impl IntoResponse {
    let session_id = Uuid::new_v4();
    metrics::counter!("rivet_tool_calls_total", "tool" => payload.name.clone()).increment(1);

    let call_entry = state.audit_writer.get_hasher().create_entry(
        session_id,
        EntryType::ToolCall,
        serde_json::to_string(&payload).unwrap_or_default().as_bytes(),
        state.audit_writer.get_last_hash(),
    );
    let _ = state.audit_writer.append(call_entry);

    match crate::mcp::proxy::execute_tool(&state.tool_registry, &payload.name, payload.arguments)
        .await
    {
        Ok(result) => {
            let res_entry = state.audit_writer.get_hasher().create_entry(
                session_id,
                EntryType::ToolResult,
                serde_json::to_string(&result).unwrap_or_default().as_bytes(),
                state.audit_writer.get_last_hash(),
            );
            let _ = state.audit_writer.append(res_entry);
            (StatusCode::OK, Json(result)).into_response()
        }
        Err(e) => {
            let err_json = serde_json::json!({ "error": e });
            let err_entry = state.audit_writer.get_hasher().create_entry(
                session_id,
                EntryType::BackendError,
                serde_json::to_string(&err_json).unwrap_or_default().as_bytes(),
                state.audit_writer.get_last_hash(),
            );
            let _ = state.audit_writer.append(err_entry);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(err_json)).into_response()
        }
    }
}

#[tracing::instrument(skip(state, payload))]
async fn read_resource_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ResourceReadRequest>,
) -> impl IntoResponse {
    let session_id = Uuid::new_v4();

    // For simplicity, we could log this as a tool call or create a new entry type.
    // Reusing ToolCall for MVP or just logging as Request. We will just use Request here since we don't have ResourceRead in EntryType.
    let call_entry = state.audit_writer.get_hasher().create_entry(
        session_id,
        EntryType::Request,
        serde_json::to_string(&payload).unwrap_or_default().as_bytes(),
        state.audit_writer.get_last_hash(),
    );
    let _ = state.audit_writer.append(call_entry);

    match crate::mcp::proxy::read_resource(&state.tool_registry, &payload.uri).await {
        Ok(result) => {
            let res_entry = state.audit_writer.get_hasher().create_entry(
                session_id,
                EntryType::Response,
                serde_json::to_string(&result).unwrap_or_default().as_bytes(),
                state.audit_writer.get_last_hash(),
            );
            let _ = state.audit_writer.append(res_entry);
            (StatusCode::OK, Json(result)).into_response()
        }
        Err(e) => {
            let err_json = serde_json::json!({ "error": e });
            let err_entry = state.audit_writer.get_hasher().create_entry(
                session_id,
                EntryType::BackendError,
                serde_json::to_string(&err_json).unwrap_or_default().as_bytes(),
                state.audit_writer.get_last_hash(),
            );
            let _ = state.audit_writer.append(err_entry);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(err_json)).into_response()
        }
    }
}

#[tracing::instrument(skip(state, payload))]
async fn get_prompt_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<PromptGetRequest>,
) -> impl IntoResponse {
    let session_id = Uuid::new_v4();

    let call_entry = state.audit_writer.get_hasher().create_entry(
        session_id,
        EntryType::Request,
        serde_json::to_string(&payload).unwrap_or_default().as_bytes(),
        state.audit_writer.get_last_hash(),
    );
    let _ = state.audit_writer.append(call_entry);

    match crate::mcp::proxy::get_prompt(&state.tool_registry, &payload.name, payload.arguments)
        .await
    {
        Ok(result) => {
            let res_entry = state.audit_writer.get_hasher().create_entry(
                session_id,
                EntryType::Response,
                serde_json::to_string(&result).unwrap_or_default().as_bytes(),
                state.audit_writer.get_last_hash(),
            );
            let _ = state.audit_writer.append(res_entry);
            (StatusCode::OK, Json(result)).into_response()
        }
        Err(e) => {
            let err_json = serde_json::json!({ "error": e });
            let err_entry = state.audit_writer.get_hasher().create_entry(
                session_id,
                EntryType::BackendError,
                serde_json::to_string(&err_json).unwrap_or_default().as_bytes(),
                state.audit_writer.get_last_hash(),
            );
            let _ = state.audit_writer.append(err_entry);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(err_json)).into_response()
        }
    }
}

async fn mcp_sse_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let session_id = Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::channel(100);

    state
        .mcp_sessions
        .write()
        .await
        .insert(session_id.clone(), McpSession { sender: tx.clone() });

    let endpoint_url = format!("/mcp/messages?session_id={}", session_id);
    let event = Event::default().event("endpoint").data(endpoint_url);

    let _ = tx.send(Ok(event)).await;

    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
    Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::new())
}

#[derive(serde::Deserialize, Debug)]
struct McpMessageQuery {
    session_id: String,
}

#[tracing::instrument(skip(state, payload))]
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
                            "tools": {},
                            "resources": {},
                            "prompts": {}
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
            "resources/list" => {
                let resources = state.tool_registry.get_all_resources().await;
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "resources": resources
                    }
                });
                let event = Event::default().event("message").data(response.to_string());
                let _ = sender.send(Ok(event)).await;
            }
            "prompts/list" => {
                let prompts = state.tool_registry.get_all_prompts().await;
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "prompts": prompts
                    }
                });
                let event = Event::default().event("message").data(response.to_string());
                let _ = sender.send(Ok(event)).await;
            }
            "tools/call" => {
                if let Some(params) = payload.get("params") {
                    if let Some(name) = params.get("name").and_then(|n| n.as_str()) {
                        metrics::counter!("rivet_tool_calls_total", "tool" => name.to_string())
                            .increment(1);
                        let arguments = params
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({}));

                        let audit_id = Uuid::new_v4();
                        let call_entry = state.audit_writer.get_hasher().create_entry(
                            audit_id,
                            EntryType::ToolCall,
                            serde_json::to_string(&payload).unwrap_or_default().as_bytes(),
                            state.audit_writer.get_last_hash(),
                        );
                        let _ = state.audit_writer.append(call_entry);

                        match crate::mcp::proxy::execute_tool(&state.tool_registry, name, arguments)
                            .await
                        {
                            Ok(result) => {
                                let res_entry = state.audit_writer.get_hasher().create_entry(
                                    audit_id,
                                    EntryType::ToolResult,
                                    serde_json::to_string(&result).unwrap_or_default().as_bytes(),
                                    state.audit_writer.get_last_hash(),
                                );
                                let _ = state.audit_writer.append(res_entry);

                                let response = serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": result
                                });
                                let event =
                                    Event::default().event("message").data(response.to_string());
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
                                let event =
                                    Event::default().event("message").data(response.to_string());
                                let _ = sender.send(Ok(event)).await;
                            }
                        }
                    }
                }
            }
            "resources/read" => {
                if let Some(params) = payload.get("params") {
                    if let Some(uri) = params.get("uri").and_then(|u| u.as_str()) {
                        match crate::mcp::proxy::read_resource(&state.tool_registry, uri).await {
                            Ok(result) => {
                                let response = serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": result
                                });
                                let event =
                                    Event::default().event("message").data(response.to_string());
                                let _ = sender.send(Ok(event)).await;
                            }
                            Err(e) => {
                                let response = serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32602,
                                        "message": e
                                    }
                                });
                                let event =
                                    Event::default().event("message").data(response.to_string());
                                let _ = sender.send(Ok(event)).await;
                            }
                        }
                    }
                }
            }
            "prompts/get" => {
                if let Some(params) = payload.get("params") {
                    if let Some(name) = params.get("name").and_then(|n| n.as_str()) {
                        let arguments = params.get("arguments").cloned();
                        match crate::mcp::proxy::get_prompt(&state.tool_registry, name, arguments)
                            .await
                        {
                            Ok(result) => {
                                let response = serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": result
                                });
                                let event =
                                    Event::default().event("message").data(response.to_string());
                                let _ = sender.send(Ok(event)).await;
                            }
                            Err(e) => {
                                let response = serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32602,
                                        "message": e
                                    }
                                });
                                let event =
                                    Event::default().event("message").data(response.to_string());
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

#[tracing::instrument(skip(state, req))]
async fn proxy_handler(
    State(state): State<Arc<AppState>>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let start_time = std::time::Instant::now();
    let session_id = Uuid::new_v4();
    let path = req.uri().path().to_string();
    metrics::counter!("rivet_requests_total", "path" => path.clone()).increment(1);
    let query = req.uri().query().unwrap_or_default().to_string();

    let method = req.method().clone();
    let original_headers = req.headers().clone();

    let body_bytes = req
        .into_body()
        .collect()
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?
        .to_bytes();

    let request_entry = state.audit_writer.get_hasher().create_entry(
        session_id,
        EntryType::Request,
        &body_bytes,
        state.audit_writer.get_last_hash(),
    );
    let _ = state.audit_writer.append(request_entry);

    let (requested_model, is_streaming, parsed_request) = request_routing_info(&path, &body_bytes);

    let cache_key = if let Some(cache) = &state.cache {
        if let Some(key) = generate_cache_key(&method, is_streaming, &path, &body_bytes) {
            if let Some(cached_resp) = cache.get(&key).await {
                metrics::counter!("rivet_cache_hits_total", "path" => path.clone()).increment(1);
                return Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "application/json")
                    .body(Body::from(cached_resp))
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
            }
            Some(key)
        } else {
            None
        }
    } else {
        None
    };

    let mut retries = 0;
    let max_retries = 3;
    let mut backoff = Duration::from_millis(100);

    loop {
        let backend = match state
            .router
            .load_balancer
            .next_backend(requested_model.as_deref())
        {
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

        let mut url = backend.config.endpoint.clone();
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

        if let Some(key) = &backend.config.api_key {
            let actual_key = if key.starts_with("$") {
                std::env::var(&key[1..]).unwrap_or_else(|_| key.clone())
            } else {
                key.clone()
            };
            if let Ok(header_value) = axum::http::HeaderValue::from_str(&format!("Bearer {}", actual_key)) {
                headers.insert(axum::http::header::AUTHORIZATION, header_value);
            } else {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
        }

        let reqwest_request = state
            .router
            .http_client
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
                    metrics::histogram!("rivet_backend_latency_seconds", "backend" => backend.config.name.clone())
                        .record(start_time.elapsed().as_secs_f64());
                    return construct_response(
                        resp,
                        session_id,
                        state.clone(),
                        is_streaming,
                        parsed_request.clone(),
                        start_time,
                        cache_key,
                    )
                    .await;
                }
            }
            Ok(resp) => {
                backend.record_success();
                metrics::histogram!("rivet_backend_latency_seconds", "backend" => backend.config.name.clone())
                    .record(start_time.elapsed().as_secs_f64());
                return construct_response(
                    resp,
                    session_id,
                    state.clone(),
                    is_streaming,
                    parsed_request.clone(),
                    start_time,
                    cache_key,
                )
                .await;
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

fn request_routing_info(path: &str, body: &[u8]) -> (Option<String>, bool, Option<ChatRequest>) {
    if path.ends_with("/chat/completions") {
        if let Ok(chat_req) = serde_json::from_slice::<ChatRequest>(body) {
            return (
                Some(chat_req.model.clone()),
                chat_req.stream,
                Some(chat_req),
            );
        }
    } else if path.ends_with("/embeddings") {
        if let Ok(embed_req) = serde_json::from_slice::<EmbeddingRequest>(body) {
            return (Some(embed_req.model), false, None);
        }
    }

    (None, false, None)
}

pub(crate) fn generate_cache_key(
    method: &axum::http::Method,
    is_streaming: bool,
    path: &str,
    body_bytes: &[u8],
) -> Option<u64> {
    if method == axum::http::Method::POST
        && !is_streaming
        && (path.ends_with("/chat/completions") || path.ends_with("/embeddings"))
    {
        let mut hasher = seahash::SeaHasher::new();
        std::hash::Hash::hash(&path, &mut hasher);
        std::hash::Hash::hash(&body_bytes, &mut hasher);
        Some(std::hash::Hasher::finish(&hasher))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::request_routing_info;

    #[test]
    fn extracts_chat_model_and_stream_flag() {
        let body = br#"{"model":"google/gemma-4-26b-a4b","messages":[],"stream":true}"#;
        let (model, streaming, parsed) = request_routing_info("/v1/chat/completions", body);

        assert_eq!(model.as_deref(), Some("google/gemma-4-26b-a4b"));
        assert!(streaming);
        assert!(parsed.is_some());
    }

    #[test]
    fn extracts_embedding_model() {
        let body = br#"{"model":"text-embedding-embeddinggemma-300m-qat","input":"hello"}"#;
        let (model, streaming, parsed) = request_routing_info("/v1/embeddings", body);

        assert_eq!(
            model.as_deref(),
            Some("text-embedding-embeddinggemma-300m-qat")
        );
        assert!(!streaming);
        assert!(parsed.is_none());
    }

    #[test]
    fn ignores_invalid_or_unrelated_requests() {
        let (model, streaming, parsed) = request_routing_info("/v1/unknown", br#"{"model":"x"}"#);

        assert!(model.is_none());
        assert!(!streaming);
        assert!(parsed.is_none());
    }
}

async fn construct_response(
    reqwest_response: reqwest::Response,
    session_id: Uuid,
    state: Arc<AppState>,
    is_streaming: bool,
    parsed_request: Option<ChatRequest>,
    start_time: std::time::Instant,
    cache_key: Option<u64>,
) -> Result<Response, StatusCode> {
    let mut response_builder = Response::builder().status(reqwest_response.status());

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
        response_builder
            .body(body)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    } else {
        // Non-streaming: buffer the body, run gates, then return
        let resp_bytes = reqwest_response
            .bytes()
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .to_vec();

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
                GateDecision::Redact {
                    redacted_response_body,
                    ..
                } => {
                    if let Some(body) = redacted_response_body {
                        final_bytes = body;
                    }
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

        if let Some(key) = cache_key {
            if let Some(cache) = &state.cache {
                cache
                    .insert(key, bytes::Bytes::from(final_bytes.clone()))
                    .await;
            }
        }

        response_builder
            .body(Body::from(final_bytes))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
}

#[cfg(test)]
mod middleware_tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
        routing::get,
        Router,
    };
    use tower::ServiceExt;
    use tempfile::NamedTempFile;
    use crate::config::{Config, ServerConfig, RateLimitConfig};

    fn create_test_state(api_keys: Vec<String>, rate_limit: Option<RateLimitConfig>) -> Arc<AppState> {
        let temp_audit = NamedTempFile::new().unwrap();
        let config = Config {
            server: ServerConfig {
                port: 8080,
                host: "127.0.0.1".to_string(),
                audit_log: temp_audit.path().to_str().unwrap().to_string(),
                signing_key: None,
                api_keys,
            },
            metrics: None,
            rate_limit,
            backends: vec![],
            mcp_servers: vec![],
            gates: vec![],
            cache: None,
        };

        let client = reqwest::Client::builder().build().unwrap();
        let router_state = Arc::new(RouterState::new(&config, client.clone()));
        let audit_writer = Arc::new(AuditWriter::new(&config.server.audit_log, None).unwrap());
        let tool_registry = Arc::new(McpRegistry::new(vec![], client));
        let gate_pipeline = Arc::new(GatePipeline::new(&config, router_state.clone()));

        let rate_limiter = config.rate_limit.as_ref().and_then(|rl| {
            std::num::NonZeroU32::new(rl.requests_per_minute).map(|rpm| {
                let quota = governor::Quota::per_minute(rpm);
                Arc::new(RateLimiter::direct(quota))
            })
        });

        Arc::new(AppState {
            config: Arc::new(ArcSwap::from_pointee(config)),
            router: router_state,
            audit_writer,
            tool_registry,
            gate_pipeline,
            mcp_sessions: tokio::sync::RwLock::new(std::collections::HashMap::new()),
            cache: None,
            rate_limiter,
        })
    }

    #[tokio::test]
    async fn test_auth_middleware() {
        let state = create_test_state(vec!["valid_key".to_string()], None);
        
        let app = Router::new()
            .route("/", get(|| async { "OK" }))
            .route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                auth_middleware,
            ));

        let req = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        let req = Request::builder()
            .uri("/")
            .header(header::AUTHORIZATION, "Bearer wrong_key")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        let req = Request::builder()
            .uri("/")
            .header(header::AUTHORIZATION, "Bearer valid_key")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_rate_limit_middleware() {
        let state = create_test_state(
            vec![], 
            Some(RateLimitConfig { requests_per_minute: 2 })
        );
        
        let app = Router::new()
            .route("/", get(|| async { "OK" }))
            .route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                rate_limit_middleware,
            ));

        let req1 = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res1 = app.clone().oneshot(req1).await.unwrap();
        assert_eq!(res1.status(), StatusCode::OK);

        let req2 = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res2 = app.clone().oneshot(req2).await.unwrap();
        assert_eq!(res2.status(), StatusCode::OK);

        let req3 = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res3 = app.clone().oneshot(req3).await.unwrap();
        assert_eq!(res3.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn test_cache_key_generation() {
        let method = axum::http::Method::POST;
        let is_streaming = false;
        let path = "/v1/chat/completions";
        let body = b"{\"model\":\"gpt-4\"}";

        let key1 = generate_cache_key(&method, is_streaming, path, body);
        assert!(key1.is_some());

        let key2 = generate_cache_key(&method, is_streaming, path, body);
        assert_eq!(key1, key2);

        let key3 = generate_cache_key(&method, is_streaming, path, b"{\"model\":\"gpt-3.5-turbo\"}");
        assert_ne!(key1, key3);

        let key4 = generate_cache_key(&method, is_streaming, "/v1/embeddings", body);
        assert_ne!(key1, key4);

        let key5 = generate_cache_key(&method, true, path, body);
        assert!(key5.is_none());

        let key6 = generate_cache_key(&axum::http::Method::GET, is_streaming, path, body);
        assert!(key6.is_none());
    }
}
