use reqwest::Client;
use serde_json::Value;
use std::sync::Arc;

pub struct McpClient {
    url: String,
    http_client: Client,
}

impl McpClient {
    pub async fn connect(
        _name: String,
        url: String,
        http_client: Client,
    ) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self { url, http_client }))
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let req_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params
        });

        let resp = self
            .http_client
            .post(&self.url)
            .json(&req_body)
            .send()
            .await
            .map_err(|e| format!("Failed to send request: {}", e))?;

        let json: Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse response: {}", e))?;

        if let Some(error) = json.get("error") {
            return Err(error.to_string());
        }

        Ok(json)
    }
}
