pub mod backend;
pub mod circuit_breaker;
pub mod load_balancer;

use std::sync::Arc;
use crate::config::Config;
use load_balancer::LoadBalancer;
use backend::Backend;
use reqwest::Client;
use std::time::Duration;

pub struct RouterState {
    pub load_balancer: LoadBalancer,
    pub http_client: Client,
}

impl RouterState {
    pub fn new(config: &Config, http_client: Client) -> Self {
        let backends: Vec<Arc<Backend>> = config.backends
            .iter()
            .map(|b| Arc::new(Backend::new(b.clone())))
            .collect();

        Self {
            load_balancer: LoadBalancer::new(backends),
            http_client,
        }
    }
    
    pub fn start_health_checks(router_state: Arc<RouterState>) {
        tokio::spawn(async move {
            loop {
                for backend in router_state.load_balancer.get_backends() {
                    let mut url = backend.config.url.clone();
                    if url.ends_with("/v1") {
                        url = url.trim_end_matches("/v1").to_string();
                    }
                    let health_url = format!("{}/models", url); // simple healthcheck via /models
                    
                    let mut req = router_state.http_client.get(&health_url);
                    if let Some(env_var) = &backend.config.api_key_env {
                        if let Ok(key) = std::env::var(env_var) {
                            req = req.bearer_auth(key);
                        }
                    }
                    
                    match req.send().await {
                        Ok(resp) if resp.status().is_success() => {
                            backend.set_healthy(true);
                        }
                        _ => {
                            backend.set_healthy(false);
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }
}
