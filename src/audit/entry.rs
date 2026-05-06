use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use ed25519_dalek::Signature;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: Uuid,
    pub session_id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub entry_type: EntryType,
    pub payload_hash: [u8; 32],
    pub prev_hash: [u8; 32],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>, // Store as base64 string for easier JSON serialization if needed, or implement custom
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EntryType {
    Request,
    Response,
    ToolCall,
    ToolResult,
    GateDecision,
    BackendError,
    SessionStart,
    SessionEnd,
}
