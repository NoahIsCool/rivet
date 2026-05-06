FROM rust:1.75 AS builder

WORKDIR /usr/src/rivet
COPY . .

RUN cargo build --release

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y ca-certificates && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/src/rivet/target/release/rivet /usr/local/bin/rivet

RUN mkdir -p /var/log/rivet && mkdir -p /etc/rivet

CMD ["rivet", "serve"]
