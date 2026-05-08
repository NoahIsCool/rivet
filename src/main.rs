use arc_swap::ArcSwap;
use clap::{Parser, Subcommand};
use metrics_exporter_prometheus::PrometheusBuilder;
use notify::{Config as NotifyConfig, Event, RecommendedWatcher, RecursiveMode, Watcher};
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::trace::{RandomIdGenerator, Sampler, SdkTracerProvider};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, Registry};

mod audit;
mod config;
mod gates;
mod mcp;
mod metrics;
mod router;
mod server;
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
    let cli = Cli::parse();

    match cli.command {
        Commands::Serve { config } => {
            let config_contents = fs::read_to_string(&config)
                .unwrap_or_else(|_| panic!("Failed to read config file at {:?}", config));
            let cfg: Config =
                toml::from_str(&config_contents).expect("Failed to parse config file");

            let fmt_layer = tracing_subscriber::fmt::layer();
            let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

            if let Some(metrics_cfg) = &cfg.metrics {
                if metrics_cfg.enabled {
                    let provider = SdkTracerProvider::builder()
                        .with_sampler(Sampler::AlwaysOn)
                        .with_id_generator(RandomIdGenerator::default())
                        .build();
                    opentelemetry::global::set_tracer_provider(provider.clone());

                    let tracer = provider.tracer("rivet");
                    let telemetry_layer = tracing_opentelemetry::layer().with_tracer(tracer);

                    Registry::default()
                        .with(env_filter)
                        .with(fmt_layer)
                        .with(telemetry_layer)
                        .init();

                    let builder = PrometheusBuilder::new();
                    let handle = builder
                        .install_recorder()
                        .expect("Failed to install Prometheus recorder");
                    let _ = metrics::PROMETHEUS_HANDLE.set(handle);
                } else {
                    Registry::default().with(env_filter).with(fmt_layer).init();
                }
            } else {
                Registry::default().with(env_filter).with(fmt_layer).init();
            }

            let shared_config = Arc::new(ArcSwap::from_pointee(cfg.clone()));

            let config_clone = shared_config.clone();
            let config_path = config.clone();

            tokio::task::spawn_blocking(move || {
                let (tx, rx) = std::sync::mpsc::channel();
                let mut watcher = RecommendedWatcher::new(tx, NotifyConfig::default())
                    .expect("Failed to create config watcher");

                // Watch the directory containing the config file to handle editors that replace the file
                let watch_path = config_path.parent().unwrap_or(std::path::Path::new(""));
                let watch_path = if watch_path.as_os_str().is_empty() {
                    std::path::Path::new(".")
                } else {
                    watch_path
                };

                watcher
                    .watch(watch_path, RecursiveMode::NonRecursive)
                    .expect("Failed to watch config directory");

                for res in rx {
                    match res {
                        Ok(Event {
                            kind: notify::EventKind::Modify(_),
                            paths,
                            ..
                        })
                        | Ok(Event {
                            kind: notify::EventKind::Create(_),
                            paths,
                            ..
                        }) => {
                            if paths.iter().any(|p| {
                                p == &config_path || p.file_name() == config_path.file_name()
                            }) {
                                println!("Config file changed, reloading...");
                                match fs::read_to_string(&config_path) {
                                    Ok(contents) => match toml::from_str::<Config>(&contents) {
                                        Ok(new_cfg) => {
                                            config_clone.store(Arc::new(new_cfg));
                                            println!("Config reloaded successfully.");
                                        }
                                        Err(e) => {
                                            eprintln!("Failed to parse reloaded config: {}", e)
                                        }
                                    },
                                    Err(e) => {
                                        eprintln!("Failed to read reloaded config file: {}", e)
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });

            let app = server::create_router(shared_config.clone());
            let addr = format!("{}:{}", cfg.server.host, cfg.server.port);
            let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();

            println!("Rivet listening on {}", addr);
            axum::serve(listener, app).await.unwrap();
        }
        Commands::Verify {
            log_path,
            public_key,
        } => {
            tracing_subscriber::fmt::init();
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
