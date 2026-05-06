use crate::audit::entry::AuditEntry;
use crate::audit::chain::ChainHasher;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use ed25519_dalek::SigningKey;

pub struct AuditWriter {
    file: Mutex<File>,
    hasher: ChainHasher,
    last_hash: Mutex<[u8; 32]>,
}

impl AuditWriter {
    pub fn new<P: AsRef<Path>>(path: P, signing_key: Option<SigningKey>) -> std::io::Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;

        let last_hash = [0u8; 32];

        Ok(Self {
            file: Mutex::new(file),
            hasher: ChainHasher::new(signing_key),
            last_hash: Mutex::new(last_hash),
        })
    }

    pub fn append(&self, entry: AuditEntry) -> std::io::Result<[u8; 32]> {
        let mut file = self.file.lock().unwrap();
        let mut last_hash = self.last_hash.lock().unwrap();

        let mut linked_entry = entry;
        linked_entry.prev_hash = *last_hash;

        let entry_hash = ChainHasher::hash_entry(&linked_entry);
        
        let json = serde_json::to_string(&linked_entry).unwrap();
        writeln!(file, "{}", json)?;
        file.flush()?;

        *last_hash = entry_hash;
        Ok(entry_hash)
    }

    pub fn get_hasher(&self) -> &ChainHasher {
        &self.hasher
    }
    
    pub fn get_last_hash(&self) -> [u8; 32] {
        *self.last_hash.lock().unwrap()
    }
}
