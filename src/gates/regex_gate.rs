use crate::config::GateConfig;
use crate::gates::gate::{Gate, GateContext, GateDecision};
use async_trait::async_trait;
use regex::Regex;

pub struct RegexGate {
    config: GateConfig,
    patterns: Vec<Regex>,
}

impl RegexGate {
    pub fn new(config: GateConfig) -> Self {
        let mut patterns = Vec::new();
        if config.properties.get("builtin").map(|s| s.as_str()) == Some("pii_defaults") {
            // Basic PII patterns
            patterns.push(Regex::new(r"\b\d{3}-\d{2}-\d{4}\b").unwrap()); // SSN
            patterns.push(Regex::new(r"\b(?:\d[ -]*?){13,16}\b").unwrap()); // CC
            patterns
                .push(Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Z|a-z]{2,}\b").unwrap()); // Email
                                                                                                    // Phone: require at least 10 digits, but with a word boundary check
                                                                                                    // that avoids matching bare 10-digit numbers (like Unix timestamps)
            patterns.push(Regex::new(r"\b\d{3}[-.]\d{3}[-.]\d{4}\b").unwrap()); // 123-456-7890 or 123.456.7890
            patterns.push(Regex::new(r"\(\d{3}\)\s*\d{3}[-.]\d{4}\b").unwrap());
            // (123) 456-7890
        }

        Self { config, patterns }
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
                let action = self
                    .config
                    .properties
                    .get("action")
                    .map(|s| s.as_str())
                    .unwrap_or("flag");
                match action {
                    "block" => {
                        return GateDecision::Block {
                            reason: "PII detected".to_string(),
                        }
                    }
                    "flag" => {
                        return GateDecision::Flag {
                            reason: "PII detected".to_string(),
                        }
                    }
                    "redact" => {
                        return GateDecision::Redact {
                            reason: "PII detected".to_string(),
                            redacted_request: None,
                            redacted_response_body: Some(redacted_str.into_bytes()),
                        }
                    }
                    _ => {}
                }
            }
        }

        GateDecision::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GateConfig;

    fn make_config() -> GateConfig {
        let mut properties = std::collections::HashMap::new();
        properties.insert("builtin".into(), "pii_defaults".into());
        properties.insert("action".into(), "redact".into());

        GateConfig {
            name: "pii".into(),
            r#type: "regex_patterns".into(),
            properties,
        }
    }

    #[test]
    fn phone_regex_does_not_match_bare_timestamp() {
        // A 10-digit Unix timestamp should NOT be flagged as a phone number
        let body = br#"{"created": 1778089637}"#;
        let body_str = std::str::from_utf8(body).unwrap();

        let gate = RegexGate::new(make_config());
        let phone_patterns: Vec<_> = gate
            .patterns
            .iter()
            .filter(|p| p.is_match("123-456-7890"))
            .collect();

        for pat in &phone_patterns {
            assert!(
                !pat.is_match(body_str),
                "phone pattern {:?} should not match Unix timestamp {}",
                pat,
                body_str
            );
        }
    }

    #[test]
    fn phone_regex_matches_formatted_phone_numbers() {
        let gate = RegexGate::new(make_config());

        let test_cases: &[(&str, bool)] = &[
            ("Call me at 123-456-7890", true),
            ("555.123.4567 is my number", true),
            ("Reach me at (800) 123-4567", true),
            ("Unix timestamp 1778089637 here", false),
            ("Just a number 12345", false),
        ];

        for (input, should_match) in test_cases {
            let matched = gate.patterns.iter().any(|p| p.is_match(input));
            assert_eq!(
                matched, *should_match,
                "input {:?}: expected match={} but got match={}",
                input, should_match, matched
            );
        }
    }

    #[test]
    fn redact_action_replaces_pii_in_llm_response() {
        let body = br#"{"created": 1778089637, "model": "gpt-4", "choices": [{"message": {"content": "My email is john@example.com and my SSN is 123-45-6789"}}]}"#;

        let gate = RegexGate::new(make_config());
        let ctx = GateContext {
            session_id: uuid::Uuid::new_v4(),
            request: None,
            response: None,
            response_body: body.to_vec(),
            tools_used: vec![],
            latency_ms: 100,
        };

        let decision = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(gate.evaluate(&ctx));

        match decision {
            GateDecision::Redact {
                redacted_response_body,
                ..
            } => {
                let redacted = String::from_utf8(redacted_response_body.unwrap()).unwrap();
                assert!(
                    !redacted.contains("john@example.com"),
                    "email should be redacted"
                );
                assert!(!redacted.contains("123-45-6789"), "SSN should be redacted");
                assert!(
                    redacted.contains("1778089637"),
                    "timestamp should NOT be redacted: {}",
                    redacted
                );
                assert!(
                    redacted.contains("[REDACTED]"),
                    "redacted marker should appear"
                );
            }
            other => panic!("expected Redact but got {:?}", other),
        }
    }
}
