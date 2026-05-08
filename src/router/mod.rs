pub mod backend;
pub mod circuit_breaker;
pub mod load_balancer;

use crate::config::Config;
use backend::Backend;
use load_balancer::LoadBalancer;
use reqwest::Client;
use std::sync::Arc;
use std::time::Duration;

pub struct RouterState {
    pub load_balancer: LoadBalancer,
    pub http_client: Client,
}

impl RouterState {
    pub fn new(config: &Config, http_client: Client) -> Self {
        let backends: Vec<Arc<Backend>> = config
            .backends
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
                    let mut endpoint = backend.config.endpoint.clone();
                    if endpoint.ends_with("/v1") {
                        endpoint = endpoint.trim_end_matches("/v1").to_string();
                    }
                    let health_url = format!("{}/v1/models", endpoint);

                    let mut req = router_state.http_client.get(&health_url);
                    if let Some(key) = &backend.config.api_key {
                        let actual_key = if key.starts_with("$") {
                            std::env::var(&key[1..]).unwrap_or_else(|_| key.clone())
                        } else {
                            key.clone()
                        };
                        req = req.bearer_auth(actual_key);
                    }

                    match req.send().await {
                        Ok(resp) if resp.status().is_success() => {
                            tracing::debug!("Health check passed for {}", backend.config.name);
                            backend.set_healthy(true);
                        }
                        Ok(resp) => {
                            tracing::warn!(
                                "Health check failed for {} with status {}: {}",
                                backend.config.name,
                                resp.status(),
                                health_url
                            );
                            backend.set_healthy(false);
                        }
                        Err(e) => {
                            tracing::warn!(
                                "Health check failed for {}: {} - url: {}",
                                backend.config.name,
                                e,
                                health_url
                            );
                            backend.set_healthy(false);
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }
}
