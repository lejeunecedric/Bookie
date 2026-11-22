//! Bookie CLI — wiring only (all logic lives in the lib).
//!
//! `bookie serve --config <path>` boots the server; `bookie hash-password`
//! prints an argon2id PHC string for `[admin] password_hash` (D-02);
//! `bookie --version` prints the crate version.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use anyhow::{Context, Result};
use argon2::{Argon2, PasswordHasher};
use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(name = "bookie", version, about = "Self-hosted meeting scheduler (CalDAV + SQLite)", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run the booking server
    Serve {
        /// Path to config.toml (default search: ./config.toml then /etc/bookie/config.toml)
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Print an argon2id PHC hash for [admin] password_hash
    HashPassword {
        /// Password to hash (omit to be prompted)
        #[arg(long)]
        password: Option<String>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Serve { config }) => {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(serve(config))?;
        }
        Some(Command::HashPassword { password }) => hash_password(password)?,
        None => {
            // No subcommand: print help and exit non-zero like a normal CLI.
            use clap::CommandFactory;
            Cli::command().print_help()?;
            println!();
            std::process::exit(2);
        }
    }
    Ok(())
}

fn hash_password(password: Option<String>) -> Result<()> {
    let password = match password {
        Some(p) => p,
        None => {
            eprint!("Password: ");
            io::stderr().flush().ok();
            let mut line = String::new();
            io::stdin()
                .lock()
                .read_line(&mut line)
                .context("reading password from stdin")?;
            line.trim_end_matches(['\n', '\r']).to_string()
        }
    };
    if password.is_empty() {
        anyhow::bail!("password is empty");
    }
    // argon2 0.6 default is argon2id (PITFALLS security table); the salt is
    // generated from the OS RNG automatically (password-hash 0.6).
    let hash = Argon2::default()
        .hash_password(password.as_bytes())
        .context("hashing password")?;
    println!("{hash}");
    Ok(())
}

async fn serve(config_path: Option<PathBuf>) -> Result<()> {
    // Config/migration failures abort with clear stderr (boot-fail split).
    let file_cfg =
        bookie::config::load_config_or_default(config_path.as_deref()).context("loading config")?;
    let rt_cfg = bookie::config::resolve(file_cfg).context("validating config")?;
    init_tracing();
    tracing::info!(bind_addr = %rt_cfg.server.bind_addr, "config resolved");

    // The exact production sequence the acceptance tests drive.
    let (store, rt_cfg) = bookie::boot_open(rt_cfg).await.context("boot")?;
    let bind_addr = rt_cfg.server.bind_addr.clone();
    let state = bookie::http::AppState {
        store: std::sync::Arc::new(store),
        cfg: std::sync::Arc::new(rt_cfg),
        calendar: std::sync::Arc::new(bookie::calendar::NoopProvider),
        clock: || chrono::Utc::now(),
        rate: std::sync::Arc::new(bookie::http::middleware::RateState::default()),
    };
    let app = bookie::http::build_router(state);

    // ConnectInfo<IpAddr> feeds the SEC-03 limiter's socket-IP key —
    // without it every client would share one fallback bucket.
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .context("binding listener")?;
    let addr = listener.local_addr().context("listener address")?;
    tracing::info!(addr = %addr, version = env!("CARGO_PKG_VERSION"), "bookie serving");
    // Graceful shutdown: SIGTERM (systemd stop) or Ctrl-C drains in-flight
    // requests, then the process exits 0 ("copy one file, run anywhere").
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("serving")?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => tracing::info!("SIGINT received, draining"),
        _ = terminate => tracing::info!("SIGTERM received, draining"),
    }
}

fn init_tracing() {
    // Logging carries method/path/status only — never bodies or PII.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
