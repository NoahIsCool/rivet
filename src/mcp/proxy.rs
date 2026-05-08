use crate::mcp::registry::McpRegistry;
use serde_json::Value;

pub async fn execute_tool(
    registry: &McpRegistry,
    namespaced_tool_name: &str,
    arguments: Value,
) -> Result<Value, String> {
    let tool_info = registry
        .get_tool(namespaced_tool_name)
        .await
        .ok_or_else(|| "Tool not found".to_string())?;

    let client = registry
        .get_client(&tool_info.server_name)
        .await
        .ok_or_else(|| "MCP Client not found".to_string())?;

    let result = client
        .call(
            "tools/call",
            serde_json::json!({
                "name": tool_info.original_name,
                "arguments": arguments
            }),
        )
        .await?;

    Ok(result.get("result").cloned().unwrap_or(Value::Null))
}

pub async fn read_resource(registry: &McpRegistry, uri: &str) -> Result<Value, String> {
    let res_info = registry
        .get_resource(uri)
        .await
        .ok_or_else(|| "Resource not found".to_string())?;

    let client = registry
        .get_client(&res_info.server_name)
        .await
        .ok_or_else(|| "MCP Client not found".to_string())?;

    let result = client
        .call(
            "resources/read",
            serde_json::json!({
                "uri": res_info.original_uri
            }),
        )
        .await?;

    Ok(result.get("result").cloned().unwrap_or(Value::Null))
}

pub async fn get_prompt(
    registry: &McpRegistry,
    namespaced_prompt_name: &str,
    arguments: Option<Value>,
) -> Result<Value, String> {
    let prompt_info = registry
        .get_prompt(namespaced_prompt_name)
        .await
        .ok_or_else(|| "Prompt not found".to_string())?;

    let client = registry
        .get_client(&prompt_info.server_name)
        .await
        .ok_or_else(|| "MCP Client not found".to_string())?;

    let mut params = serde_json::json!({
        "name": prompt_info.original_name
    });

    if let Some(args) = arguments {
        if let Some(obj) = params.as_object_mut() {
            obj.insert("arguments".to_string(), args);
        }
    }

    let result = client.call("prompts/get", params).await?;

    Ok(result.get("result").cloned().unwrap_or(Value::Null))
}
