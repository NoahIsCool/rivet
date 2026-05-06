use async_trait::async_trait;
use regex::Regex;
use std::sync::Arc;
use crate::gates::gate::{Gate, GateContext, GateDecision};
use crate::config::GateConfig;

pub struct RegexGate {
    config: GateConfig,
    patterns: Vec<Regex>,
}

impl RegexGate {
    pub fn new(config: GateConfig) -> Self {
        let mut patterns = Vec::new();
        if config.builtin.as_deref() == Some("pii_defaults") {
            // Basic PII patterns
            patterns.push(Regex::new(r"\b\d{3}-\d{2}-\d{4}\b").unwrap()); // SSN
            patterns.push(Regex::new(r"\b(?:\d[ -]*?){13,16}\b").unwrap()); // CC
            patterns.push(Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Z|a-z]{2,}\b").unwrap()); // Email
            patterns.push(Regex::new(r"\b\d{3}[-.]?\d{3}[-.]?\d{4}\b").unwrap()); // Phone
        }

        Self {
            config,
            patterns,
        }
    }
}

#[async_trait]
impl Gate for RegexGate {
    fn name(&self) -> &str {
        &self.config.name
    }

    async fn evaluate(&self, ctx: &GateContext) -> GateDecision {
        if let Ok(body_str) = std::str::from_utf8(&ctx.response_body) {
            let mut matched = false;
            let mut redacted_str = body_str.to_string();

            for pat in &self.patterns {
                if pat.is_match(&redacted_str) {
                    matched = true;
                    redacted_str = pat.replace_all(&redacted_str, "[REDACTED]").to_string();
                }
            }

            if matched {
                match self.config.action.as_str() {
                    "block" => return GateDecision::Block { reason: "PII detected".to_string() },
                    "flag" => return GateDecision::Flag { reason: "PII detected".to_string() },
                    "redact" => return GateDecision::Redact { 
                        reason: "PII detected".to_string(),
                        redacted_response: redacted_str.into_bytes(),
                    },
                    _ => {}
                }
            }
        }
        
        GateDecision::Allow
    }
}
