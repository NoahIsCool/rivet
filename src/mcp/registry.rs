use crate::config::McpServerConfig;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpTool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespacedTool {
    pub original_name: String,
    pub server_name: String,
    pub tool: McpTool,
}

pub struct ToolRegistry {
    http_client: Client,
    servers: Vec<McpServerConfig>,
    tools: RwLock<HashMap<String, NamespacedTool>>,
}

impl ToolRegistry {
    pub fn new(servers: Vec<McpServerConfig>, http_client: Client) -> Self {
        Self {
            http_client,
            servers,
            tools: RwLock::new(HashMap::new()),
        }
    }

    pub async fn refresh(&self) {
        let mut new_tools = HashMap::new();
        for server in &self.servers {
            // Assume MCP servers expose a /tools endpoint or we send a jsonrpc request
            // For MVP, assume it's an HTTP POST to the URL with a json-rpc request for tools/list
            let req_body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {}
            });

            match self.http_client.post(&server.url).json(&req_body).send().await {
                Ok(resp) => {
                    if let Ok(json) = resp.json::<Value>().await {
                        if let Some(tools_arr) = json.get("result").and_then(|r| r.get("tools")).and_then(|t| t.as_array()) {
                            for tool_val in tools_arr {
                                if let Ok(mut tool) = serde_json::from_value::<McpTool>(tool_val.clone()) {
                                    let namespaced_name = format!("{}/{}", server.name, tool.name);
                                    let original_name = tool.name.clone();
                                    tool.name = namespaced_name.clone();
                                    
                                    new_tools.insert(namespaced_name, NamespacedTool {
                                        original_name,
                                        server_name: server.name.clone(),
                                        tool,
                                    });
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    tracing::error!("Failed to fetch tools from MCP server {}: {}", server.name, e);
                }
            }
        }

        let mut write_guard = self.tools.write().await;
        *write_guard = new_tools;
    }

    pub async fn get_all_tools(&self) -> Vec<McpTool> {
        let read_guard = self.tools.read().await;
        read_guard.values().map(|nt| nt.tool.clone()).collect()
    }
    
    pub async fn get_tool(&self, name: &str) -> Option<NamespacedTool> {
        let read_guard = self.tools.read().await;
        read_guard.get(name).cloned()
    }
    
    pub fn get_server_url(&self, server_name: &str) -> Option<String> {
        self.servers.iter().find(|s| s.name == server_name).map(|s| s.url.clone())
    }
}
