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
    // Task 2 (01-01) wires boot_open + the axum router + graceful shutdown here.
    anyhow::bail!("HTTP serving is wired in plan 01-01 task 2");
}

fn init_tracing() {
    // Logging carries method/path/status only — never bodies or PII.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
