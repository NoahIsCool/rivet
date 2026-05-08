use crate::config::BackendConfig;
use crate::router::circuit_breaker::CircuitBreaker;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

#[allow(dead_code)]
pub struct Backend {
    pub config: BackendConfig,
    
    // We use AtomicBool and AtomicUsize for health flags and request counts.
    // This allows lock-free increments and reads during the incredibly hot path 
    // of load balancer selection.
    pub is_healthy: AtomicBool,
    pub active_requests: AtomicUsize,
    pub circuit_breaker: CircuitBreaker,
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
