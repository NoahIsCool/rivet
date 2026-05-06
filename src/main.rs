use clap::{Parser, Subcommand};
use std::fs;
use std::path::PathBuf;

mod config;
mod server;
mod router;
mod mcp;
mod audit;
mod gates;
mod metrics;
mod types;

use config::Config;

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the rivet proxy server
    Serve {
        #[arg(short, long, value_name = "FILE", default_value = "config.toml")]
        config: PathBuf,
    },
    /// Verify an audit log chain
    Verify {
        #[arg(value_name = "LOG_FILE")]
        log_path: PathBuf,
        
        #[arg(short, long, value_name = "KEY_FILE")]
        public_key: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Serve { config } => {
            let config_contents = fs::read_to_string(&config)
                .expect(&format!("Failed to read config file at {:?}", config));
            let cfg: Config = toml::from_str(&config_contents)
                .expect("Failed to parse config file");

            let app = server::create_router(cfg.clone());
            let addr = format!("{}:{}", cfg.server.host, cfg.server.port);
            let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
            
            println!("Rivet listening on {}", addr);
            axum::serve(listener, app).await.unwrap();
        }
        Commands::Verify { log_path, public_key } => {
            // Read public key if provided
            let pk = public_key.map(|p| {
                let key_bytes = fs::read(&p).expect("Failed to read public key");
                // Expecting exactly 32 bytes for ed25519
                let mut bytes = [0u8; 32];
                bytes.copy_from_slice(&key_bytes[..32]);
                ed25519_dalek::VerifyingKey::from_bytes(&bytes).expect("Invalid ed25519 public key")
            });
            
            match audit::verify::verify_log(log_path, pk.as_ref()) {
                Ok(_) => {
                    println!("Audit log verification passed.");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("Audit log verification failed: {}", e);
                    std::process::exit(1);
                }
            }
        }
    }
}
