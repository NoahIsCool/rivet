use crate::audit::entry::AuditEntry;
use base64::{engine::general_purpose, Engine as _};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::Digest;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

pub fn verify_log<P: AsRef<Path>>(
    path: P,
    public_key: Option<&VerifyingKey>,
) -> Result<(), String> {
    let file = File::open(path).map_err(|e| format!("Failed to open log file: {}", e))?;
    let reader = BufReader::new(file);

    let mut expected_prev_hash = [0u8; 32];
    let mut count = 0;

    for (i, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| format!("Error reading line {}: {}", i + 1, e))?;
        if line.trim().is_empty() {
            continue;
        }

        let entry: AuditEntry = serde_json::from_str(&line)
            .map_err(|e| format!("Failed to parse JSON on line {}: {}", i + 1, e))?;

        if entry.prev_hash != expected_prev_hash {
            return Err(format!(
                "Hash chain broken at line {}: expected prev_hash {:?}, got {:?}",
                i + 1,
                expected_prev_hash,
                entry.prev_hash
            ));
        }

        let mut entry_for_hash = entry.clone();
        entry_for_hash.signature = None;
        let entry_bytes_for_hash = serde_json::to_vec(&entry_for_hash).unwrap();

        let mut hasher = sha2::Sha256::new();
        hasher.update(&entry_bytes_for_hash);
        let current_hash: [u8; 32] = hasher.finalize().into();

        if let Some(pub_key) = public_key {
            if let Some(sig_b64) = &entry.signature {
                let sig_bytes = general_purpose::STANDARD
                    .decode(sig_b64)
                    .map_err(|e| format!("Invalid base64 signature on line {}: {}", i + 1, e))?;

                let sig = Signature::from_slice(&sig_bytes)
                    .map_err(|e| format!("Invalid signature format on line {}: {}", i + 1, e))?;

                pub_key.verify(&entry_bytes_for_hash, &sig).map_err(|e| {
                    format!("Signature verification failed on line {}: {}", i + 1, e)
                })?;
            } else {
                return Err(format!("Missing signature on line {}", i + 1));
            }
        }

        expected_prev_hash = current_hash;
        count += 1;
    }

    println!("Successfully verified {} entries.", count);
    Ok(())
}
