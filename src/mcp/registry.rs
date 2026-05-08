use crate::config::McpServerConfig;
use crate::mcp::client::McpClient;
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
    #[serde(alias = "inputSchema")]
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(rename = "mimeType", skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpPromptArgument {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpPrompt {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<McpPromptArgument>>,
}

#[cfg(test)]
mod tests {
    use super::McpTool;
    use serde_json::json;

    #[test]
    fn deserializes_standard_mcp_input_schema_field() {
        let tool: McpTool = serde_json::from_value(json!({
            "name": "convert_document",
            "description": "Convert a document",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string" }
                }
            }
        }))
        .expect("tool should deserialize using MCP inputSchema field");

        assert_eq!(tool.name, "convert_document");
        assert_eq!(tool.input_schema["type"], "object");
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespacedTool {
    pub original_name: String,
    pub server_name: String,
    pub tool: McpTool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespacedResource {
    pub original_uri: String,
    pub server_name: String,
    pub resource: McpResource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespacedPrompt {
    pub original_name: String,
    pub server_name: String,
    pub prompt: McpPrompt,
}

pub struct McpRegistry {
    http_client: Client,
    servers: Vec<McpServerConfig>,
    tools: RwLock<HashMap<String, NamespacedTool>>,
    resources: RwLock<HashMap<String, NamespacedResource>>,
    prompts: RwLock<HashMap<String, NamespacedPrompt>>,
    clients: RwLock<HashMap<String, Arc<McpClient>>>,
}

impl McpRegistry {
    pub fn new(servers: Vec<McpServerConfig>, http_client: Client) -> Self {
        Self {
            http_client,
            servers,
            tools: RwLock::new(HashMap::new()),
            resources: RwLock::new(HashMap::new()),
            prompts: RwLock::new(HashMap::new()),
            clients: RwLock::new(HashMap::new()),
        }
    }

    pub async fn refresh(&self) {
        let mut new_tools = HashMap::new();
        let mut new_resources = HashMap::new();
        let mut new_prompts = HashMap::new();

        for server in &self.servers {
            let client = {
                let mut clients = self.clients.write().await;
                if let Some(c) = clients.get(&server.name) {
                    c.clone()
                } else {
                    let c = match McpClient::connect(
                        server.name.clone(),
                        server.url.clone(),
                        self.http_client.clone(),
                    )
                    .await
                    {
                        Ok(client) => client,
                        Err(e) => {
                            tracing::error!(
                                "Failed to connect to MCP server {}: {}",
                                server.name,
                                e
                            );
                            continue;
                        }
                    };
                    clients.insert(server.name.clone(), c.clone());
                    c
                }
            };

            // Fetch Tools
            match client.call("tools/list", serde_json::json!({})).await {
                Ok(json) => {
                    if let Some(tools_arr) = json
                        .get("result")
                        .and_then(|r| r.get("tools"))
                        .and_then(|t| t.as_array())
                    {
                        for tool_val in tools_arr {
                            if let Ok(mut tool) =
                                serde_json::from_value::<McpTool>(tool_val.clone())
                            {
                                let namespaced_name = format!("{}/{}", server.name, tool.name);
                                let original_name = tool.name.clone();
                                tool.name = namespaced_name.clone();

                                new_tools.insert(
                                    namespaced_name,
                                    NamespacedTool {
                                        original_name,
                                        server_name: server.name.clone(),
                                        tool,
                                    },
                                );
                            }
                        }
                    }
                }
                Err(e) => tracing::error!(
                    "Failed to fetch tools from MCP server {}: {}",
                    server.name,
                    e
                ),
            }

            // Fetch Resources
            match client.call("resources/list", serde_json::json!({})).await {
                Ok(json) => {
                    if let Some(res_arr) = json
                        .get("result")
                        .and_then(|r| r.get("resources"))
                        .and_then(|t| t.as_array())
                    {
                        for res_val in res_arr {
                            if let Ok(res) = serde_json::from_value::<McpResource>(res_val.clone())
                            {
                                let original_uri = res.uri.clone();
                                new_resources.insert(
                                    original_uri.clone(),
                                    NamespacedResource {
                                        original_uri,
                                        server_name: server.name.clone(),
                                        resource: res,
                                    },
                                );
                            }
                        }
                    }
                }
                Err(e) => tracing::error!(
                    "Failed to fetch resources from MCP server {}: {}",
                    server.name,
                    e
                ),
            }

            // Fetch Prompts
            match client.call("prompts/list", serde_json::json!({})).await {
                Ok(json) => {
                    if let Some(prompts_arr) = json
                        .get("result")
                        .and_then(|r| r.get("prompts"))
                        .and_then(|t| t.as_array())
                    {
                        for prompt_val in prompts_arr {
                            if let Ok(mut prompt) =
                                serde_json::from_value::<McpPrompt>(prompt_val.clone())
                            {
                                let namespaced_name = format!("{}/{}", server.name, prompt.name);
                                let original_name = prompt.name.clone();
                                prompt.name = namespaced_name.clone();

                                new_prompts.insert(
                                    namespaced_name,
                                    NamespacedPrompt {
                                        original_name,
                                        server_name: server.name.clone(),
                                        prompt,
                                    },
                                );
                            }
                        }
                    }
                }
                Err(e) => tracing::error!(
                    "Failed to fetch prompts from MCP server {}: {}",
                    server.name,
                    e
                ),
            }
        }

        *self.tools.write().await = new_tools;
        *self.resources.write().await = new_resources;
        *self.prompts.write().await = new_prompts;
    }

    pub async fn get_all_tools(&self) -> Vec<McpTool> {
        let read_guard = self.tools.read().await;
        read_guard.values().map(|nt| nt.tool.clone()).collect()
    }

    pub async fn get_tool(&self, name: &str) -> Option<NamespacedTool> {
        let read_guard = self.tools.read().await;
        read_guard.get(name).cloned()
    }

    pub async fn get_all_resources(&self) -> Vec<McpResource> {
        let read_guard = self.resources.read().await;
        read_guard.values().map(|nr| nr.resource.clone()).collect()
    }

    pub async fn get_resource(&self, uri: &str) -> Option<NamespacedResource> {
        let read_guard = self.resources.read().await;
        read_guard.get(uri).cloned()
    }

    pub async fn get_all_prompts(&self) -> Vec<McpPrompt> {
        let read_guard = self.prompts.read().await;
        read_guard.values().map(|np| np.prompt.clone()).collect()
    }

    pub async fn get_prompt(&self, name: &str) -> Option<NamespacedPrompt> {
        let read_guard = self.prompts.read().await;
        read_guard.get(name).cloned()
    }

    pub async fn get_client(&self, server_name: &str) -> Option<Arc<McpClient>> {
        let guard = self.clients.read().await;
        guard.get(server_name).cloned()
    }
}
