use crate::audit::entry::{AuditEntry, EntryType};
use sha2::{Digest, Sha256};
use ed25519_dalek::{Signer, SigningKey};
use uuid::Uuid;
use chrono::Utc;

pub struct ChainHasher {
    signing_key: Option<SigningKey>,
}

impl ChainHasher {
    pub fn new(signing_key: Option<SigningKey>) -> Self {
        Self { signing_key }
    }

    pub fn create_entry(
        &self,
        session_id: Uuid,
        entry_type: EntryType,
        payload: &[u8],
        prev_hash: [u8; 32],
    ) -> AuditEntry {
        let mut hasher = Sha256::new();
        hasher.update(payload);
        let payload_hash: [u8; 32] = hasher.finalize().into();

        let mut entry = AuditEntry {
            id: Uuid::new_v4(),
            session_id,
            timestamp: Utc::now(),
            entry_type,
            payload_hash,
            prev_hash,
            signature: None,
        };

        if let Some(key) = &self.signing_key {
            let entry_bytes = serde_json::to_vec(&entry).unwrap();
            let sig = key.sign(&entry_bytes);
            // Convert sig to base64
            use base64::{engine::general_purpose, Engine as _};
            entry.signature = Some(general_purpose::STANDARD.encode(sig.to_bytes()));
        }

        entry
    }

    pub fn hash_entry(entry: &AuditEntry) -> [u8; 32] {
        let mut hasher = Sha256::new();
        // Hash the entry excluding the signature
        let mut entry_clone = entry.clone();
        entry_clone.signature = None;
        let bytes = serde_json::to_vec(&entry_clone).unwrap();
        hasher.update(&bytes);
        hasher.finalize().into()
    }
}
