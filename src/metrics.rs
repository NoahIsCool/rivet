use axum::{response::IntoResponse, http::StatusCode};
use prometheus::{Encoder, TextEncoder, Registry};
use std::sync::Arc;
use lazy_static::lazy_static;

lazy_static! {
    pub static ref REGISTRY: Registry = Registry::new();
}

pub async fn metrics_handler() -> impl IntoResponse {
    let mut buffer = vec![];
    let encoder = TextEncoder::new();
    let metric_families = REGISTRY.gather();
    
    if let Err(_) = encoder.encode(&metric_families, &mut buffer) {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to encode metrics".to_string());
    }

    (StatusCode::OK, String::from_utf8(buffer).unwrap())
}
