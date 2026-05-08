use crate::types::{ChatRequest, ChatResponse};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

#[allow(dead_code)]
pub struct GateContext {
    pub session_id: Uuid,
    pub request: Option<ChatRequest>, // Optional because it might not be a chat request
    pub response: Option<ChatResponse>,
    pub response_body: Vec<u8>,
    pub tools_used: Vec<ToolCall>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum GateDecision {
    Pass,
    Flag {
        reason: String,
    },
    Redact {
        reason: String,
        redacted_request: Option<ChatRequest>,
        redacted_response_body: Option<Vec<u8>>,
    },
    Block {
        reason: String,
    },
}

#[async_trait]
pub trait Gate: Send + Sync {
    #[allow(dead_code)]
    fn name(&self) -> &str;
    async fn evaluate(&self, context: &GateContext) -> GateDecision;
}
