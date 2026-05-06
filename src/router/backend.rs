use crate::config::BackendConfig;
use reqwest::Client;
use std::sync::atomic::{AtomicUsize, Ordering, AtomicBool};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use crate::router::circuit_breaker::CircuitBreaker;

pub struct Backend {
    pub config: BackendConfig,
    pub is_healthy: AtomicBool,
    pub circuit_breaker: CircuitBreaker,
    pub active_requests: AtomicUsize,
    // Add latency tracking (e.g. rolling p95) later
}

impl Backend {
    pub fn new(config: BackendConfig) -> Self {
        Self {
            config,
            is_healthy: AtomicBool::new(true),
            circuit_breaker: CircuitBreaker::new(5, Duration::from_secs(30)),
            active_requests: AtomicUsize::new(0),
        }
    }

    pub fn set_healthy(&self, healthy: bool) {
        self.is_healthy.store(healthy, Ordering::Release);
    }

    pub fn is_available(&self) -> bool {
        self.is_healthy.load(Ordering::Acquire) && self.circuit_breaker.is_allowed()
    }

    pub fn record_success(&self) {
        self.circuit_breaker.record_success();
    }

    pub fn record_failure(&self) {
        self.circuit_breaker.record_failure();
    }
}
