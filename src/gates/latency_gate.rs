use crate::config::GateConfig;
use crate::gates::gate::{Gate, GateContext, GateDecision};
use async_trait::async_trait;

pub struct LatencyGate {
    config: GateConfig,
}

impl LatencyGate {
    pub fn new(config: GateConfig) -> Self {
        Self { config }
    }
}

#[async_trait]
impl Gate for LatencyGate {
    fn name(&self) -> &str {
        &self.config.name
    }

    async fn evaluate(&self, ctx: &GateContext) -> GateDecision {
        let max_ms_str = self.config.properties.get("max_ms");
        if let Some(max_ms_str) = max_ms_str {
            if let Ok(max_ms) = max_ms_str.parse::<u64>() {
                if ctx.latency_ms > max_ms {
                    let action = self
                        .config
                        .properties
                        .get("action")
                        .map(|s| s.as_str())
                        .unwrap_or("flag");
                    return match action {
                        "block" => GateDecision::Block {
                            reason: format!(
                                "Latency {}ms exceeded threshold {}ms",
                                ctx.latency_ms, max_ms
                            ),
                        },
                        "flag" => GateDecision::Flag {
                            reason: format!(
                                "Latency {}ms exceeded threshold {}ms",
                                ctx.latency_ms, max_ms
                            ),
                        },
                        _ => GateDecision::Pass,
                    };
                }
            }
        }
        GateDecision::Pass
    }
}
