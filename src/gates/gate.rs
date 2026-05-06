use async_trait::async_trait;
use uuid::Uuid;
use crate::types::{ChatRequest, ChatResponse};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

pub struct GateContext {
    pub session_id: Uuid,
    pub request: Option<ChatRequest>, // Optional because it might not be a chat request
    pub response: Option<ChatResponse>,
    pub response_body: Vec<u8>,
    pub tools_used: Vec<ToolCall>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub enum GateDecision {
    Allow,
    Flag { reason: String },
    Block { reason: String },
    Redact { reason: String, redacted_response: Vec<u8> },
}

#[async_trait]
pub trait Gate: Send + Sync {
    fn name(&self) -> &str;
    async fn evaluate(&self, ctx: &GateContext) -> GateDecision;
}
