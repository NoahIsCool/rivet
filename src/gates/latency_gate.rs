use async_trait::async_trait;
use crate::gates::gate::{Gate, GateContext, GateDecision};
use crate::config::GateConfig;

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
        if let Some(max_ms) = self.config.max_ms {
            if ctx.latency_ms > max_ms {
                return match self.config.action.as_str() {
                    "block" => GateDecision::Block { reason: format!("Latency {}ms exceeded threshold {}ms", ctx.latency_ms, max_ms) },
                    "flag" => GateDecision::Flag { reason: format!("Latency {}ms exceeded threshold {}ms", ctx.latency_ms, max_ms) },
                    _ => GateDecision::Allow,
                };
            }
        }
        GateDecision::Allow
    }
}
