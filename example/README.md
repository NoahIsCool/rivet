# Rivet MCP Middleware Demo

This example demonstrates Rivet functioning as a fully-compliant **MCP Server (over SSE)**.

Open WebUI can connect directly to Rivet as an MCP Server. Rivet acts as a proxy/middleware for any downstream tools, unifying them into a single MCP endpoint and capturing all tool executions in its tamper-evident audit log.

## Start Docker Services

```bash
docker compose up -d --build
```

Rivet will start at `http://localhost:8083` and Open WebUI at `http://localhost:3006`.

## Configure Open WebUI

1. Log into Open WebUI at `http://localhost:3006` (create any admin account).
2. Go to **Workspace > Tools > MCP Servers** (or Admin Settings > MCP Servers depending on version).
3. Click **Add Server**.
4. Set **Type** to `SSE`.
5. Set **URL** to `http://rivet:8080/mcp/sse`.
6. Save and enable it.

Open WebUI will now fetch the `get_weather` tool via Rivet's MCP implementation. When you use the tool in a chat, Open WebUI sends the execution request to Rivet, which logs it and forwards it downstream!

## Verify Logging

After using a tool in Open WebUI, verify the audit log captured the interaction securely:

```bash
docker compose exec rivet rivet verify /var/log/rivet/audit.bin
```
