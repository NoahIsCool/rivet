# Rivet — Secure AI Fabric Gateway

[![Rust](https://img.shields.io/badge/Rust-Production%20Grade-orange.svg)](https://www.rust-lang.org/)

**Rivet** is a production-grade Rust binary that acts as a unified middleware layer between client applications and AI infrastructure. It combines LLM inference routing, MCP (Model Context Protocol) server aggregation, tamper-evident audit logging, and inline quality gates into a single deployable service.

Rivet is designed to be a drop-in proxy for teams running multiple LLM backends (like vLLM, Anthropic, or OpenAI) and MCP servers. It provides a single unified API endpoint, a complete cryptographically verifiable record of every interaction, and configurable quality/safety checks — with zero external runtime dependencies like Python or Node.js.

## Architecture Flow

```mermaid
flowchart TB
    Client["Client Applications\n(e.g., n8n, OpenAI SDK)"] -- "POST /v1/chat/completions\n(OpenAI Compatible API)" --> Rivet

    subgraph "Rivet Gateway"
        direction TB
        Router["LLM Router\n(Load Balancing, Circuit Breakers)"]
        Gates["Inline Quality Gates\n(PII Regex, LLM Judge, etc.)"]
        MCPAgg["MCP Aggregator\n(Unified Tool Registry)"]
        Audit["Audit Logger\n(Merkle Chain)"]

        Router <--> Gates
        Router <--> MCPAgg
        
        Router -. "Log Requests/Responses" .-> Audit
        Gates -. "Log Decisions" .-> Audit
        MCPAgg -. "Log Tool Calls" .-> Audit
    end

    Rivet --> Router

    subgraph "AI Infrastructure"
        direction LR
        subgraph "Backend LLMs"
            LLM1["vLLM (Fast)"]
            LLM2["vLLM (Smart)"]
            Anthropic["Anthropic API"]
        end

        subgraph "MCP Servers"
            MCP1["MCP: Documents"]
            MCP2["MCP: Code"]
            MCP3["MCP: Web"]
        end
    end

    Router -- "Inference Routing\n(Streaming)" --> LLM1
    Router --> LLM2
    Router --> Anthropic

    MCPAgg -- "Resolved Tool Calls" --> MCP1
    MCPAgg --> MCP2
    MCPAgg --> MCP3
```

## Key Features

### 1. LLM Router & Load Balancer
Exposes a single OpenAI-compatible API (`POST /v1/chat/completions`, `POST /v1/embeddings`) that transparently routes requests across configured backends.
- **Routing Strategies:** Round-robin (with weights), least-latency, model-affinity, and cost-aware routing.
- **Resiliency:** Built-in health check loops, circuit breakers (open after N failures), and per-request retry budgets with exponential backoff.
- **Zero-Copy Streaming:** Streaming responses are passed through immediately without buffering.

### 2. MCP Server Aggregation
Automatically connects to all configured [Model Context Protocol (MCP)](https://modelcontextprotocol.io) servers on startup, discovers their tool registries, and merges them into a single unified tool list for clients.
- Resolves namespace collisions automatically (e.g., `documents/search`, `code/execute`).
- Clients only see one flat tool registry; Rivet handles topology and forwarding behind the scenes.

### 3. Tamper-Evident Audit Logger
Every interaction (requests, responses, tool calls, gate decisions, errors) is appended to an audit log as a **Merkle chain**. 
- Each entry commits to the previous entry's hash, making undetected tampering or deletion impossible.
- Provides a built-in `rivet verify <log_path>` CLI command to cryptographically verify log integrity without needing access to the original systems or models.

### 4. Inline Quality Gates
A configurable pipeline of checks that run on every response before returning it to the client. Gate actions include `allow`, `flag`, `block`, or `redact`. Built-in gates:
- **Regex Patterns (`regex_patterns`):** Automatically redact PII (SSN, credit cards, emails, phones) using built-in or custom regex.
- **LLM Judge (`llm_judge`):** Forwards the response to a fast local model for hallucination or safety checks before returning it to the user.
- **Token Count & Latency Thresholds:** Flag or block responses that exceed defined resource limits.

## Quick Start

1. **Clone and Build**
   ```bash
   cargo build --release
   ```

2. **Configure**
   Copy the example config and adjust your backends:
   ```bash
   cp config.example.toml config.toml
   ```

3. **Run**
   ```bash
   ./target/release/rivet serve --config config.toml
   ```
   *(Alternatively, run the included `docker-compose.yml` for a complete stack with mock backends).*

## Configuration

Rivet is configured via a single TOML file. No environment variable soup required.

```toml
[server]
port        = 8080
audit_log   = "/var/log/rivet/audit.bin"

[[backends]]
name   = "fast"
url    = "http://vllm-1:80/v1"
model  = "claude-3-haiku-20240307"
weight = 3

[[mcp_servers]]
name = "documents"
url  = "http://mcp-docs:80"

[[gates]]
name    = "pii"
type    = "regex_patterns"
builtin = "pii_defaults"
action  = "redact"
```
*(See `config.example.toml` for all available options).*

## API Surface

Clients using the standard OpenAI SDK can simply point their `base_url` to Rivet with zero code changes.

**Inference (OpenAI-compatible)**
- `POST /v1/chat/completions`
- `POST /v1/embeddings`
- `GET  /v1/models`

**Admin & Observability**
- `GET  /health` - Backend health, MCP server status, and gate status
- `GET  /metrics` - Prometheus metrics integration
- `GET  /tools` - Unified MCP tool registry view
- `POST /audit/verify` - Verify audit log integrity
- `GET  /audit/export` - Stream audit log as JSONL

## Design Philosophy

- **Zero Runtime Dependencies:** Compiles to a single static binary. No Node.js or Python environments to manage.
- **Air-Gap Ready:** Can run entirely offline with local models and without telemetry or "phone home" behavior.
- **Stateless & Scalable:** Horizontally scalable with no persistence required beyond the OS-level append-only audit log.
- **High Performance:** Built on `tokio` and `axum` to ensure zero-copy streaming and minimal overhead in the critical request path.
