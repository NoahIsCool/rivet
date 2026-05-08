use crate::config::GateConfig;
use crate::gates::gate::{Gate, GateContext, GateDecision};
use crate::router::RouterState;
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;

pub struct LlmJudgeGate {
    config: GateConfig,
    router: Arc<RouterState>,
}

impl LlmJudgeGate {
    pub fn new(config: GateConfig, router: Arc<RouterState>) -> Self {
        Self { config, router }
    }
}

#[async_trait]
impl Gate for LlmJudgeGate {
    fn name(&self) -> &str {
        &self.config.name
    }

    async fn evaluate(&self, ctx: &GateContext) -> GateDecision {
        // Find the backend to use for judging
        let backend_name = match self.config.properties.get("backend") {
            Some(n) => n,
            None => return GateDecision::Pass, // Misconfigured
        };

        let backend = self
            .router
            .load_balancer
            .get_backends()
            .iter()
            .find(|b| b.config.name == *backend_name);

        let backend = match backend {
            Some(b) => b.clone(),
            None => return GateDecision::Pass, // Backend not found
        };

        let prompt = match self.config.properties.get("prompt") {
            Some(p) => p,
            None => return GateDecision::Pass,
        };

        let content_to_judge = String::from_utf8_lossy(&ctx.response_body);

        // Make an internal request to the backend
        let req_body = serde_json::json!({
            "model": backend.config.models.first().map(|s| s.as_str()).unwrap_or(""),
            "messages": [
                {
                    "role": "user",
                    "content": format!("{}\n\nResponse to judge:\n{}", prompt, content_to_judge)
                }
            ],
            "stream": false
        });

        let mut url = backend.config.endpoint.clone();
        if url.ends_with("/v1") {
            url = url.trim_end_matches("/v1").to_string();
        }
        let target_url = format!("{}/v1/chat/completions", url);

        let mut req = self.router.http_client.post(&target_url).json(&req_body);
        if let Some(key) = &backend.config.api_key {
            let actual_key = if key.starts_with("$") {
                std::env::var(&key[1..]).unwrap_or_else(|_| key.clone())
            } else {
                key.clone()
            };
            req = req.bearer_auth(actual_key);
        }

        match req.send().await {
            Ok(resp) => {
                if let Ok(json) = resp.json::<Value>().await {
                    if let Some(content) = json
                        .pointer("/choices/0/message/content")
                        .and_then(|c| c.as_str())
                    {
                        let content_lower = content.to_lowercase();
                        if content_lower.contains("yes") {
                            let action = self
                                .config
                                .properties
                                .get("action")
                                .map(|s| s.as_str())
                                .unwrap_or("flag");
                            return match action {
                                "block" => GateDecision::Block {
                                    reason: "LLM Judge blocked content".to_string(),
                                },
                                "flag" => GateDecision::Flag {
                                    reason: "LLM Judge flagged content".to_string(),
                                },
                                _ => GateDecision::Pass,
                            };
                        }
                    }
                }
            }
            Err(_) => {
                // If judge fails, maybe fallback to allow to not break the app?
                // Or block. Let's allow for MVP.
            }
        }

        GateDecision::Pass
    }
}
