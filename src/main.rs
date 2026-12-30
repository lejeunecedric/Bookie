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
    /// Test CalDAV connectivity: walk the discovery chain and report each step
    CaldavTest {
        /// Path to config.toml (default search: ./config.toml then /etc/bookie/config.toml)
        #[arg(long)]
        config: Option<PathBuf>,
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
        Some(Command::CaldavTest { config }) => {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(caldav_test(config))?;
        }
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
    let file_config =
        bookie::config::load_config_or_default(config_path.as_deref()).context("loading config")?;
    // Runtime resolution ignores legacy SMTP; preserve it for boot's one-time
    // import before moving the file config into the resolved runtime config.
    let legacy_smtp = file_config.smtp.clone();
    let rt_cfg = bookie::config::resolve(file_config).context("validating config")?;
    init_tracing();
    tracing::info!(bind_addr = %rt_cfg.server.bind_addr, "config resolved");

    // The exact production sequence the acceptance tests drive.
    let (store, rt_cfg, smtp_manager) = bookie::boot_open(rt_cfg, legacy_smtp)
        .await
        .context("boot")?;
    let bind_addr = rt_cfg.server.bind_addr.clone();
    // 02-03 boot swap (D-10/D-11): a configured CalDAV connection gets the
    // real CaldavProvider; calendar-less installs keep the Phase 1
    // NoopProvider byte-for-byte (green-state guarantee).
    let store = std::sync::Arc::new(store);
    let cfg = std::sync::Arc::new(rt_cfg);
    let calendar = bookie::boot_provider(store.clone(), cfg.clone());
    // 05-05: the write-back writer is stateless over its per-write ctx;
    // construction never touches the network. Calendar-less installs keep
    // the D-28 fail-safe NoopWriter, mirroring boot_provider's NoopProvider.
    let calendar_writer: std::sync::Arc<dyn bookie::calendar::writer::CalendarWriter> =
        if cfg.caldav.is_empty() {
            std::sync::Arc::new(bookie::calendar::writer::NoopWriter)
        } else {
            std::sync::Arc::new(bookie::calendar::writer::CaldavWriter)
        };
    let state = bookie::http::AppState {
        store,
        cfg,
        calendar,
        clock: || chrono::Utc::now(),
        rate: std::sync::Arc::new(bookie::http::middleware::RateState::default()),
        login_rate: std::sync::Arc::new(bookie::http::middleware::RateState::default()),
        smtp_manager,
        smtp_admin: std::sync::Arc::new(bookie::http::admin::smtp::SmtpAdminState::default()),
        calendar_writer,
        drain_gate: std::sync::Arc::new(bookie::email::drain::DrainGate::new()),
    };
    // PD-32: the drain tick below and POST /api/cron/run share ONE gate —
    // the tick runs off a clone of the state before it moves into the
    // router.
    let tick_state = state.clone();
    let app = bookie::http::build_router(state);

    // ConnectInfo<IpAddr> feeds the SEC-03 limiter's socket-IP key —
    // without it every client would share one fallback bucket.
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .context("binding listener")?;
    let addr = listener.local_addr().context("listener address")?;
    tracing::info!(addr = %addr, version = env!("CARGO_PKG_VERSION"), "bookie serving");
    // PD-32 / D-25: ONE detached drain tick — 60 s interval, each tick a
    // bounded single-flight pass through the SAME gate the cron endpoint
    // uses. Detached by design: a send killed mid-shutdown leaves the row
    // `sending`, and the next boot's recover_orphans marks it dead (D-22 —
    // visible loss, never a double-send). The tick never panics the
    // server: every outcome is logged and the loop keeps going.
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
        // 05-07 (PD-49): the reconcile counter-gate — local to this loop;
        // the first pass fires at tick 60 (not tick 0 — a fresh boot's
        // first minute belongs to the drain/backlog).
        let reconcile_counter = std::sync::atomic::AtomicU64::new(0);
        loop {
            // The first tick fires immediately: a startup drain of rows
            // that came due while the process was down.
            ticker.tick().await;
            let now = (tick_state.clock)();
            // Freeze settings and transport exactly once for this complete pass.
            let snapshot = tick_state.smtp_manager.snapshot();
            match tick_state
                .drain_gate
                .try_drain(
                    tick_state.store.pool(),
                    &snapshot,
                    &*tick_state.calendar_writer,
                    &tick_state.cfg,
                    now,
                    bookie::email::drain::DRAIN_LIMIT,
                )
                .await
            {
                Ok(None) => {
                    // A pass is already running (most likely the cron
                    // endpoint) — try again next tick.
                    tracing::debug!("drain tick: a pass is already running");
                }
                Ok(Some(report)) => {
                    if report.failed + report.dead > 0 {
                        tracing::warn!(
                            processed = report.processed,
                            sent = report.sent,
                            failed = report.failed,
                            dead = report.dead,
                            "drain tick: failures recorded"
                        );
                    } else if report.processed > 0 {
                        tracing::info!(sent = report.sent, "drain tick: outbox emails sent");
                    }
                }
                Err(e) => {
                    // Warn, never panic (D-25): the next tick retries.
                    tracing::warn!(error = %e, "drain tick failed");
                }
            }
            // 05-07 (D-32): the detection-only reconcile pass — AFTER the
            // drain pass (a failed drain still allows reconcile; they are
            // independent), OUTSIDE DrainGate's lock, in its own bounded
            // scope. Warn-and-continue, never panics the tick (D-25
            // discipline). Disabled write-back short-circuits inside
            // reconcile_once before any HTTP.
            if bookie::calendar::reconcile::reconcile_due(
                &reconcile_counter,
                bookie::calendar::reconcile::RECONCILE_EVERY_TICKS,
            ) {
                match bookie::calendar::reconcile::reconcile_once(
                    tick_state.store.pool(),
                    &tick_state.cfg,
                    now,
                )
                .await
                {
                    Ok(r) => {
                        tracing::info!(
                            orphans = r.orphans,
                            ghosts = r.ghosts,
                            "calendar reconcile pass"
                        )
                    }
                    Err(e) => tracing::warn!(error = %e, "calendar reconcile failed"),
                }
            }
        }
    });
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

/// `bookie caldav-test`: walk the CalDAV discovery chain for every `[[caldav]]`
/// entry and print step-level results (step, name, status, detail). Exits 0
/// only if every step of every account succeeded (CAL-01 / D-10).
async fn caldav_test(config_path: Option<PathBuf>) -> Result<()> {
    let file_cfg =
        bookie::config::load_config_or_default(config_path.as_deref()).context("loading config")?;
    if file_cfg.caldav.is_empty() {
        println!("no [[caldav]] entries in config — nothing to test");
        return Ok(());
    }
    let mut any_failed = false;
    for (i, cal) in file_cfg.caldav.iter().enumerate() {
        if file_cfg.caldav.len() > 1 {
            println!("\n=== [[caldav]] #{i}: {} ===", cal.url);
        }
        let results = bookie::calendar::discovery::discover(
            &cal.url,
            &cal.username,
            &cal.password,
            cal.allow_private,
        )
        .await;
        for r in &results {
            println!(
                "step {}/{}: {} — {}",
                r.step,
                r.name,
                status_label(r.status),
                r.detail
            );
        }
        if results
            .iter()
            .any(|r| r.status != bookie::calendar::discovery::StepStatus::Ok)
        {
            any_failed = true;
        }
        // PD-7: Google retired app passwords, so a 401 on a google host means
        // the account must be bridged via OAuth2. One line, no lecture.
        let auth_failed = results
            .iter()
            .any(|r| r.status == bookie::calendar::discovery::StepStatus::AuthFailed);
        if auth_failed
            && let Some(host) = bookie::calendar::ssrf::url_host(&cal.url)
            && host.to_ascii_lowercase().contains("google")
        {
            println!(
                "hint: Google CalDAV requires OAuth2 — sync via vdirsyncer/DavX5 into a local password-protected calendar (see README)"
            );
        }
    }
    // Flush before process::exit (which does not run Rust stdout destructors).
    io::stdout().flush().ok();
    if any_failed {
        std::process::exit(1);
    }
    Ok(())
}

fn status_label(status: bookie::calendar::discovery::StepStatus) -> &'static str {
    use bookie::calendar::discovery::StepStatus as S;
    match status {
        S::Ok => "ok",
        S::Unresolvable => "unresolvable",
        S::Connect => "connect-error",
        S::Timeout => "timeout",
        S::Blocked => "blocked",
        S::AuthFailed => "auth-failed",
        S::Forbidden => "forbidden",
        S::NotFound => "not-found",
        S::ProxyTrap => "proxy-trap",
        S::ServerQuirk => "server-quirk",
    }
}
