use crate::mcp::registry::ToolRegistry;
use reqwest::Client;
use serde_json::Value;

pub async fn execute_tool(
    registry: &ToolRegistry,
    http_client: &Client,
    namespaced_tool_name: &str,
    arguments: Value,
) -> Result<Value, String> {
    let tool_info = registry.get_tool(namespaced_tool_name).await
        .ok_or_else(|| "Tool not found".to_string())?;

    let server_url = registry.get_server_url(&tool_info.server_name)
        .ok_or_else(|| "Server URL not found".to_string())?;

    let req_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool_info.original_name,
            "arguments": arguments
        }
    });

    let resp = http_client.post(&server_url).json(&req_body).send().await
        .map_err(|e| format!("Failed to send request: {}", e))?;

    let json: Value = resp.json().await
        .map_err(|e| format!("Failed to parse response: {}", e))?;

    if let Some(error) = json.get("error") {
        return Err(error.to_string());
    }

    Ok(json.get("result").cloned().unwrap_or(Value::Null))
}
