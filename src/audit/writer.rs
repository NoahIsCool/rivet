use crate::audit::chain::ChainHasher;
use crate::audit::entry::AuditEntry;
use ed25519_dalek::SigningKey;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::Mutex;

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

        let mut last_hash = [0u8; 32];

        // Attempt to read the last line of the file to recover the last_hash
        if let Ok(file) = File::open(path) {
            let reader = BufReader::new(file);
            let mut last_line = String::new();
            for l in reader.lines().flatten() {
                if !l.trim().is_empty() {
                    last_line = l;
                }
            }
            if !last_line.is_empty() {
                if let Ok(entry) = serde_json::from_str::<AuditEntry>(&last_line) {
                    last_hash = ChainHasher::hash_entry(&entry);
                }
            }
        }

        let file = OpenOptions::new().create(true).append(true).open(path)?;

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
