pub mod gate;
pub mod regex_gate;
pub mod latency_gate;
pub mod llm_judge_gate;

use crate::config::Config;
use crate::router::RouterState;
use std::sync::Arc;

pub use gate::{Gate, GateContext, GateDecision};
use regex_gate::RegexGate;
use latency_gate::LatencyGate;
use llm_judge_gate::LlmJudgeGate;

pub struct GatePipeline {
    gates: Vec<Box<dyn Gate>>,
}

impl GatePipeline {
    pub fn new(config: &Config, router: Arc<RouterState>) -> Self {
        let mut gates: Vec<Box<dyn Gate>> = Vec::new();

        for gate_config in &config.gates {
            match gate_config.gate_type.as_str() {
                "regex_patterns" => {
                    gates.push(Box::new(RegexGate::new(gate_config.clone())));
                }
                "latency_threshold" => {
                    gates.push(Box::new(LatencyGate::new(gate_config.clone())));
                }
                "llm_judge" => {
                    gates.push(Box::new(LlmJudgeGate::new(gate_config.clone(), router.clone())));
                }
                _ => {
                    tracing::warn!("Unknown gate type: {}", gate_config.gate_type);
                }
            }
        }

        Self { gates }
    }

    pub async fn run_gates(&self, ctx: &GateContext) -> Option<GateDecision> {
        let mut final_decision = GateDecision::Allow;
        
        for gate in &self.gates {
            let decision = gate.evaluate(ctx).await;
            match decision {
                GateDecision::Block { .. } => return Some(decision), // Short circuit on block
                GateDecision::Flag { .. } | GateDecision::Redact { .. } => {
                    final_decision = decision; // Keep highest severity (simplification)
                }
                GateDecision::Allow => {}
            }
        }

        if matches!(final_decision, GateDecision::Allow) {
            None
        } else {
            Some(final_decision)
        }
    }
}
