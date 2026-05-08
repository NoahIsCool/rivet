FROM rustlang/rust:nightly-slim AS builder

WORKDIR /usr/src/rivet
COPY . .

# Remove the locally generated Cargo.lock which was created by a nightly compiler
# and contains dependencies that require rust 1.86+
RUN rm -f Cargo.lock && cargo build --release

FROM rustlang/rust:nightly-slim

RUN apt-get update && apt-get install -y ca-certificates && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/src/rivet/target/release/rivet /usr/local/bin/rivet

RUN mkdir -p /var/log/rivet && mkdir -p /etc/rivet

CMD ["rivet", "serve"]
