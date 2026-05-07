# Rivet External Model Endpoint Demo

This example runs only the gateway-side pieces in Docker:

- Rivet at `http://localhost:8083`
- Open WebUI at `http://localhost:3006`
- A tiny mock MCP server named `weather_service`

You provide the model serving endpoints separately. They can come from LM Studio, vLLM, llama.cpp, OpenAI-compatible proxies, or any service that exposes an OpenAI-compatible `/v1` API.

## Configure Model Endpoints

Edit `example/config.toml` and update each backend to match the models you have loaded. For example, if you are using LM Studio to serve both a chat model and an embedding model simultaneously on the default port (1234), your config would look like this:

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

*Note: Use `host.docker.internal` when the model server runs on your host machine and Rivet runs in Docker.*

Set `url` to the base OpenAI-compatible API URL, including `/v1`.

Set `model` to the exact model ID your model server expects in `POST /v1/chat/completions` or `POST /v1/embeddings`.

## Start Docker Services

```bash
cd example
docker compose up -d --build
```

Open WebUI will connect to Rivet using `http://rivet:8080/v1` inside Docker. It will automatically detect your models via Rivet's aggregated `/v1/models` endpoint.

## Verify

After your model endpoints are running, verify Rivet:

```bash
# Check the aggregated model registry
curl http://localhost:8083/v1/models

# Test a chat completion (replace with your exact model name)
curl -s http://localhost:8083/v1/chat/completions \
  -H 'content-type: application/json' \
  -d '{"model":"google/gemma-4-26b-a4b","messages":[{"role":"user","content":"Say hello"}],"stream":false}'

# Test an embedding generation
curl -s http://localhost:8083/v1/embeddings \
  -H 'content-type: application/json' \
  -d '{"model":"text-embedding-embeddinggemma-300m-qat","input":"Hello world"}'
```

Verify the MCP mock tool:

```bash
curl -s http://localhost:8083/tools/call \
  -H 'content-type: application/json' \
  -d '{"name":"weather_service/get_weather","arguments":{"location":"Paris"}}'
```

Verify the audit log captured the requests, gate evaluations, and tool calls:

```bash
docker compose exec rivet rivet verify /var/log/rivet/audit.bin
```
