# Rivet MCP Middleware Demo with n8n and Docling

This example demonstrates Rivet as middleware between:

- n8n as a workflow automation client
- Rivet as the OpenAI-compatible LLM gateway and audited tool gateway
- Docling as a real downstream MCP document parsing server
- Your host model server, such as LM Studio, as the OpenAI-compatible LLM endpoint

## Architecture

```text
n8n
  -> Rivet /tools/call
  -> Rivet MCP client
  -> Docling MCP server
  -> Rivet audit log
  -> n8n
  -> Rivet /v1/chat/completions
  -> host LM Studio or other OpenAI-compatible model server
```

Rivet also exposes MCP over SSE at `http://localhost:8083/mcp/sse` for clients that natively support MCP. The n8n workflow in this example intentionally uses built-in HTTP Request nodes so it imports cleanly without community MCP nodes.

## Model Endpoint Configuration

Edit `example/config.toml` if your host model server differs from the default LM Studio setup:

```toml
[[backends]]
name   = "lmstudio-gemma-chat"
url    = "http://host.docker.internal:1234/v1"
model  = "google/gemma-4-26b-a4b"
weight = 1

[[backends]]
name   = "lmstudio-gemma-embed"
url    = "http://host.docker.internal:1234/v1"
model  = "text-embedding-embeddinggemma-300m-qat"
weight = 1
```

Use `host.docker.internal` when the model server runs on your host machine and Rivet runs in Docker.

## Start Docker Services

```bash
cd example
docker compose up -d --build
```

Rivet will start at `http://localhost:8083` and n8n will be available at `http://localhost:5678`.

## Import the n8n Workflow

1. Log into n8n at `http://localhost:5678`.
2. Go to **Workflows** and click **Import from File**.
3. Select `example/n8n-docling-workflow.json`.
4. Open the **Set PDF and Question** node.
5. Change `pdf_url`, `question`, or `model` as needed.
6. Click **Test Workflow**.

The workflow:

1. Calls Rivet's `POST /tools/call` endpoint with `docling_service/convert_document`.
2. Docling parses the PDF into Markdown/text.
3. n8n sends that parsed text to your model through Rivet's `/v1/chat/completions` endpoint.
4. Rivet logs tool calls, tool results, requests, and responses to the audit log.

## Manual Verification

List available tools:

```bash
curl http://localhost:8083/tools
```

Parse a PDF through Rivet and Docling:

```bash
curl -s http://localhost:8083/tools/call \
  -H 'content-type: application/json' \
  -d '{"name":"docling_service/convert_document","arguments":{"url":"https://www.w3.org/WAI/ER/tests/xhtml/testfiles/resources/pdf/dummy.pdf"}}'
```

Verify the audit log:

```bash
docker compose exec rivet rivet verify /var/log/rivet/audit.bin
```
