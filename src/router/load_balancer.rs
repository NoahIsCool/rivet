use crate::router::backend::Backend;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub struct LoadBalancer {
    backends: Vec<Arc<Backend>>,
    current_index: AtomicUsize,
}

impl LoadBalancer {
    pub fn new(backends: Vec<Arc<Backend>>) -> Self {
        Self {
            backends,
            current_index: AtomicUsize::new(0),
        }
    }

    pub fn next_backend(&self, model: Option<&str>) -> Option<Arc<Backend>> {
        // Simple model affinity: if a specific model is requested, try to find a backend that supports it.
        // Or if the backend config specifies a specific model, match it.
        if let Some(m) = model {
            let model_specific: Vec<_> = self
                .backends
                .iter()
                .filter(|b| {
                    b.is_available() && b.config.models.iter().any(|mod_name| mod_name == m)
                })
                .cloned()
                .collect();

            if !model_specific.is_empty() {
                let idx = self.current_index.fetch_add(1, Ordering::Relaxed) % model_specific.len();
                return Some(model_specific[idx].clone());
            }
        }

        // Weighted Round-robin (simplified: just round robin ignoring weights for now, or expand into array of weighted indices)
        // Let's implement a simple round robin over available backends
        let available: Vec<_> = self
            .backends
            .iter()
            .filter(|b| b.is_available())
            .cloned()
            .collect();

        if available.is_empty() {
            return None;
        }

        let idx = self.current_index.fetch_add(1, Ordering::Relaxed) % available.len();
        Some(available[idx].clone())
    }

    pub fn get_backends(&self) -> &Vec<Arc<Backend>> {
        &self.backends
    }
}
