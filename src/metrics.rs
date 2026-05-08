use axum::{http::StatusCode, response::IntoResponse};
use metrics_exporter_prometheus::PrometheusHandle;
use std::sync::OnceLock;

pub static PROMETHEUS_HANDLE: OnceLock<PrometheusHandle> = OnceLock::new();

pub async fn metrics_handler() -> impl IntoResponse {
    if let Some(handle) = PROMETHEUS_HANDLE.get() {
        (StatusCode::OK, handle.render())
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Metrics not configured".to_string(),
        )
    }
}
