//! TOML + env config loading (D-01, D-02).
//!
//! Two-stage shape (SaussuNet analog): raw [`FileConfig`] (serde, every section
//! defaulted so absent sections parse) → validated [`RuntimeConfig`] via
//! [`resolve`]. Env overrides use `BOOKIE__SECTION__KEY` (double-underscore)
//! and win over file values; a set-but-blank env must never shadow the file.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::NaiveDate;
use chrono_tz::Tz;
use config::{Environment, File};
use serde::Deserialize;
use thiserror::Error;

use crate::secrets::SecretString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigLoadErrorKind {
    Build,
    Deserialize,
}

impl std::fmt::Display for ConfigLoadErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Build => "build",
            Self::Deserialize => "deserialize",
        })
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    /// Validation failure at `resolve`; the message always names the offending key.
    #[error("invalid configuration: {0}")]
    Invalid(String),
    #[error("failed to load config from {path} ({kind})")]
    Load {
        path: String,
        kind: ConfigLoadErrorKind,
    },
}

type Result<T> = std::result::Result<T, ConfigError>;

// ---------------------------------------------------------------------------
// Stage 1: raw file shape — every section/field defaulted (D-01: absent
// sections parse; [smtp]/[[caldav]] accepted-but-inert until their phases).
// ---------------------------------------------------------------------------

/// Tolerant legacy `[smtp]`/env value retained only for the one-time import
/// in `boot_open`. It deliberately has no typed port or credential fields and
/// its Debug never exposes any legacy value, including plaintext passwords.
#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub struct LegacySmtpConfig(::config::Value);

impl LegacySmtpConfig {
    pub(crate) fn as_value(&self) -> &::config::Value {
        &self.0
    }
}

impl From<::config::Value> for LegacySmtpConfig {
    fn from(value: ::config::Value) -> Self {
        Self(value)
    }
}

impl std::fmt::Debug for LegacySmtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LegacySmtpConfig")
            .field("value", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct FileConfig {
    pub server: ServerSection,
    pub admin: AdminSection,
    pub host: HostSection,
    pub video: VideoSection,
    pub event_types: Vec<EventTypeDef>,
    pub availability: AvailabilitySection,
    pub smtp: LegacySmtpConfig,
    pub caldav: Vec<CaldavSection>,
    /// 05-03 / D-28: `[calendar]` write-back target selector (absent = off).
    pub calendar: CalendarSection,
    pub email: EmailSection,
    pub cron: CronSection,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerSection {
    pub bind_addr: String,
    pub base_url: String,
    pub db_path: String,
    pub accent_color: String,
    /// CIDR of a reverse proxy whose X-Forwarded-For may be trusted (01-04).
    pub trusted_proxy: Option<String>,
    /// SEC-03: requests per client IP per window (01-04 fixed-window limiter).
    pub rate_limit_rpm: u32,
    /// SEC-03: fixed-window length in seconds.
    pub rate_limit_window_secs: u64,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:3000".into(),
            base_url: "http://localhost:3000".into(),
            db_path: "bookie.db".into(),
            accent_color: "#2563eb".into(),
            trusted_proxy: None,
            // 01-SKELETON rate-limiter decision block: 30 requests / 60 s.
            rate_limit_rpm: 30,
            rate_limit_window_secs: 60,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminSection {
    /// Admin username. REQUIRED for admin login to be enabled — when blank
    /// (or absent, as in pre-username configs), admin login is DISABLED
    /// (fail closed). Never reuses email/SMTP/CalDAV credentials.
    pub username: String,
    /// Argon2id PHC string produced by `bookie hash-password` — never plaintext.
    pub password_hash: SecretString,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HostSection {
    pub slug: String,
    pub display_name: String,
    pub timezone: String,
    /// Optional recipient for cancellation/reschedule notices (D-24).
    /// Plain String — a recipient address, not a secret. Unset →
    /// visitor-only notices, no error.
    pub notify_email: Option<String>,
}

impl Default for HostSection {
    fn default() -> Self {
        Self {
            slug: "host".into(),
            display_name: "Host".into(),
            timezone: "UTC".into(),
            notify_email: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EventTypeDef {
    pub slug: String,
    pub title: String,
    pub description: String,
    pub duration_min: u32,
    pub slot_increment_min: u32,
    pub video: String,
    pub jitsi_host: Option<String>,
    pub video_url_template: Option<String>,
    // --- rule fields: parsed since Phase 1 (D-01); enforced by the engine since 02-05 ---
    pub buffer_before_min: u32,
    pub buffer_after_min: u32,
    pub min_notice_min: u32,
    pub booking_window_days: u32,
    /// Per-event custom weekly hours (seeded into availability_rules per event
    /// id; PD-19).
    pub hours: Vec<WeeklyHoursRaw>,
}

impl Default for EventTypeDef {
    fn default() -> Self {
        Self {
            slug: String::new(),
            title: String::new(),
            description: String::new(),
            duration_min: 30,
            slot_increment_min: 15,
            video: "none".into(),
            jitsi_host: None,
            video_url_template: None,
            buffer_before_min: 0,
            buffer_after_min: 0,
            min_notice_min: 0,
            booking_window_days: 0,
            hours: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WeeklyHoursRaw {
    /// Weekday name, case-insensitive ("monday".."sunday", 3-letter ok).
    pub day: String,
    /// 24h wall-clock "HH:MM".
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct DateOverrideRaw {
    /// "YYYY-MM-DD".
    pub date: String,
    /// "blocked" | "custom".
    pub kind: String,
    pub start: Option<String>,
    pub end: Option<String>,
}

/// Global video settings (999.1, D-15). `kmeet_host` is the Infomaniak
/// kMeet instance host used by `video = "kmeet"`. Unset means the
/// generation-time default `kmeet.infomaniak.com`, applied in
/// `src/video.rs` (the config layer stores intent only — mirrors how
/// `jitsi_host` defaults `meet.jit.si` there). Env override:
/// `BOOKIE__VIDEO__KMEET_HOST`; a present-but-blank value is rejected
/// at resolve() (TM-9991-01).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct VideoSection {
    pub kmeet_host: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AvailabilitySection {
    pub weekly: Vec<WeeklyHoursRaw>,
    pub date_overrides: Vec<DateOverrideRaw>,
}

fn default_true() -> bool {
    true
}

/// Per-kind enable flag (PD-39): defaults TRUE — MAIL-01/MAIL-02 are core
/// phase features and disabling is an explicit operator opt-out. The flags
/// are enforced AT SEED TIME (04-04/04-07 never create rows for disabled
/// kinds); this struct only carries them.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EmailKind {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for EmailKind {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// `[email]` section (04-03 / MAIL-04): per-kind enable flags + the
/// optional on-disk template-override directory hook (PD-35) consumed by
/// 04-05's override resolution. Absent section = all kinds enabled.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct EmailSection {
    /// Optional template-override dir shadowing the embedded templates.
    pub template_dir: Option<PathBuf>,
    pub confirmation: EmailKind,
    pub reminder: EmailKind,
    pub cancellation: EmailKind,
    pub reschedule: EmailKind,
}

/// `[cron]` section (04-03 / D-25): the secret gating `POST /api/cron/run`
/// (constant-time compare + 503-when-unset land in 04-06, TM-P4-10).
/// NO default value — absent stays unset and must remain distinguishable
/// for that 503. Env override: `BOOKIE__CRON__SECRET`. SecretString keeps
/// it out of Debug/logs (TM-P4-08).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CronSection {
    pub secret: SecretString,
}

/// CalDAV connection (Phase 2, D-10): config-driven, seeded into
/// `calendar_connections` at boot (D-11). `allow_private` opts a LAN
/// calendar out of the SSRF blocklist (SEC-02); `exclude_calendars` skips
/// calendars from busy checks, matched case-insensitively against the
/// discovered display_name (equality) or URL (substring) (D-12).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CaldavSection {
    pub url: String,
    pub username: String,
    pub password: SecretString,
    /// Default false: private/loopback/link-local ranges are blocked (SEC-02).
    pub allow_private: bool,
    pub exclude_calendars: Vec<String>,
}

/// `[calendar]` section (05-03 / D-28): write-back target selection.
/// `write_to` is a SELECTOR ONLY — it picks among the calendars already
/// DISCOVERED from the `[[caldav]]` connections (whose URLs passed the
/// Phase-2 SSRF guard): matched case-insensitively by URL substring or
/// display_name equality, mirroring `exclude_calendars`. It never invents
/// a host (SEC-02/SSRF: the value never reaches a request path) and never
/// blocks the booking flow. Fail-safe: EXACTLY ONE discovered match ⇒
/// `write_back = 1` on that row at boot; ZERO or MORE-THAN-ONE matches ⇒
/// write-back stays disabled for the whole boot (counts-only warn). An
/// empty string is treated as no match. Absent section ⇒ default (None).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CalendarSection {
    pub write_to: Option<String>,
}

// ---------------------------------------------------------------------------
// Stage 2: validated runtime shape
// ---------------------------------------------------------------------------

/// Weekday hours in the HOST zone. `day_of_week`: 0 = Monday .. 6 = Sunday
/// (chrono `num_days_from_monday` convention, matching `availability_rules`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeeklyHours {
    pub day_of_week: u32,
    pub start_min: u32,
    pub end_min: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverrideKind {
    Blocked,
    Custom,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DateOverride {
    pub date: NaiveDate,
    pub kind: OverrideKind,
    pub start_min: Option<u32>,
    pub end_min: Option<u32>,
}

/// Minimal CIDR network (IPv4 + IPv6) — `std::net::IpNet` is unstable, and
/// the plan locks "no new dependency" for the trusted-proxy check (01-04).
/// Parsed + validated at `resolve` (D-02 fail-fast); used only to decide
/// whether a socket peer may have its X-Forwarded-For honored (TM-P1-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    pub network: std::net::IpAddr,
    pub prefix: u8,
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.network, self.prefix)
    }
}

impl std::str::FromStr for Cidr {
    type Err = ();
    fn from_str(s: &str) -> std::result::Result<Self, ()> {
        let (addr, prefix) = s.split_once('/').ok_or(())?;
        let network: std::net::IpAddr = addr.parse().map_err(|_| ())?;
        let prefix: u8 = prefix.parse().map_err(|_| ())?;
        let max = match network {
            std::net::IpAddr::V4(_) => 32,
            std::net::IpAddr::V6(_) => 128,
        };
        if prefix > max {
            return Err(());
        }
        Ok(Self { network, prefix })
    }
}

impl Cidr {
    /// True when `ip` falls inside this network (manual prefix-mask compare,
    /// no external crates). Cross-family never matches.
    pub fn contains(&self, ip: &std::net::IpAddr) -> bool {
        let bytes = |a: &std::net::IpAddr| -> Vec<u8> {
            match a {
                std::net::IpAddr::V4(v4) => v4.octets().to_vec(),
                std::net::IpAddr::V6(v6) => v6.octets().to_vec(),
            }
        };
        let (net, probe) = (bytes(&self.network), bytes(ip));
        if net.len() != probe.len() {
            return false;
        }
        let full = self.prefix as usize / 8;
        let rem = self.prefix as usize % 8;
        if net[..full] != probe[..full] {
            return false;
        }
        if rem == 0 {
            return true;
        }
        let shift = 8 - rem;
        (net[full] >> shift) == (probe[full] >> shift)
    }
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: String,
    pub base_url: String,
    pub db_path: PathBuf,
    pub accent_color: String,
    /// Parsed + validated at resolve() (D-02 fail-fast): XFF is honored only
    /// when the socket peer falls inside this network (TM-P1-02).
    pub trusted_proxy: Option<Cidr>,
    pub rate_limit_rpm: u32,
    pub rate_limit_window_secs: u64,
}

#[derive(Debug, Clone)]
pub struct AdminConfig {
    /// Admin username — blank means admin login is disabled (fail closed).
    pub username: String,
    pub password_hash: SecretString,
}

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub slug: String,
    pub display_name: String,
    pub timezone: Tz,
    /// Carried through from `[host].notify_email` (D-24); None = unset.
    pub notify_email: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AvailabilityConfig {
    pub weekly: Vec<WeeklyHours>,
    pub date_overrides: Vec<DateOverride>,
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub server: ServerConfig,
    pub admin: AdminConfig,
    pub host: HostConfig,
    pub video: VideoSection,
    pub event_types: Vec<EventTypeDef>,
    pub availability: AvailabilityConfig,
    /// Inert until Phase 2.
    pub caldav: Vec<CaldavSection>,
    /// 05-03 / D-28: write-back target selector over discovered calendars.
    pub calendar: CalendarSection,
    /// 04-03: per-kind email enable flags + template-override hook (MAIL-04).
    pub email: EmailSection,
    /// 04-03: cron endpoint secret (D-25); unset → 04-06 answers 503.
    pub cron: CronSection,
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

/// Slug vocab shared by host slug and event slugs (TM-P1-04): ^[a-z0-9-]{1,64}$.
pub(crate) fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// "HH:MM" → minutes since midnight.
fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let h: u32 = h.parse().ok().filter(|v| *v < 24)?;
    let m: u32 = m.parse().ok().filter(|v| *v < 60)?;
    Some(h * 60 + m)
}

/// Weekday name → 0..=6 (Monday = 0). Accepts full and 3-letter names.
pub(crate) fn parse_day_name(s: &str) -> Option<u32> {
    match s.trim().to_ascii_lowercase().as_str() {
        "monday" | "mon" => Some(0),
        "tuesday" | "tue" => Some(1),
        "wednesday" | "wed" => Some(2),
        "thursday" | "thu" => Some(3),
        "friday" | "fri" => Some(4),
        "saturday" | "sat" => Some(5),
        "sunday" | "sun" => Some(6),
        _ => None,
    }
}

fn parse_weekly(raw: &[WeeklyHoursRaw], key_prefix: &str) -> Result<Vec<WeeklyHours>> {
    let mut out = Vec::with_capacity(raw.len());
    for (i, w) in raw.iter().enumerate() {
        let day_of_week = parse_day_name(&w.day).ok_or_else(|| {
            ConfigError::Invalid(format!(
                "{key_prefix}[{i}].day: not a weekday name: '{}'",
                w.day
            ))
        })?;
        let start_min = parse_hhmm(&w.start).ok_or_else(|| {
            ConfigError::Invalid(format!("{key_prefix}[{i}].start: not HH:MM: '{}'", w.start))
        })?;
        let end_min = parse_hhmm(&w.end).ok_or_else(|| {
            ConfigError::Invalid(format!("{key_prefix}[{i}].end: not HH:MM: '{}'", w.end))
        })?;
        if start_min >= end_min {
            return Err(ConfigError::Invalid(format!(
                "{key_prefix}[{i}].start: must be before end ({start_min} >= {end_min})"
            )));
        }
        out.push(WeeklyHours {
            day_of_week,
            start_min,
            end_min,
        });
    }
    Ok(out)
}

fn parse_date_overrides(raw: &[DateOverrideRaw]) -> Result<Vec<DateOverride>> {
    let mut out = Vec::with_capacity(raw.len());
    for (i, o) in raw.iter().enumerate() {
        let prefix = format!("availability.date_overrides[{i}]");
        let date = NaiveDate::parse_from_str(&o.date, "%Y-%m-%d").map_err(|_| {
            ConfigError::Invalid(format!("{prefix}.date: not YYYY-MM-DD: '{}'", o.date))
        })?;
        let kind = match o.kind.as_str() {
            "blocked" => OverrideKind::Blocked,
            "custom" => OverrideKind::Custom,
            other => {
                return Err(ConfigError::Invalid(format!(
                    "{prefix}.kind: must be 'blocked' or 'custom', got '{other}'"
                )));
            }
        };
        let (start_min, end_min) = match kind {
            OverrideKind::Blocked => (None, None),
            OverrideKind::Custom => {
                let s = o.start.as_deref().ok_or_else(|| {
                    ConfigError::Invalid(format!("{prefix}.start: required for kind = 'custom'"))
                })?;
                let e = o.end.as_deref().ok_or_else(|| {
                    ConfigError::Invalid(format!("{prefix}.end: required for kind = 'custom'"))
                })?;
                let sm = parse_hhmm(s)
                    .ok_or_else(|| ConfigError::Invalid(format!("{prefix}.start: not HH:MM")))?;
                let em = parse_hhmm(e)
                    .ok_or_else(|| ConfigError::Invalid(format!("{prefix}.end: not HH:MM")))?;
                if sm >= em {
                    return Err(ConfigError::Invalid(format!(
                        "{prefix}.start: must be before end"
                    )));
                }
                (Some(sm), Some(em))
            }
        };
        out.push(DateOverride {
            date,
            kind,
            start_min,
            end_min,
        });
    }
    Ok(out)
}

/// Validate a raw [`FileConfig`] into a [`RuntimeConfig`], failing fast and
/// naming the offending key (SaussuNet resolve-time validation precedent).
pub fn resolve(fc: FileConfig) -> Result<RuntimeConfig> {
    // server.bind_addr must parse as a socket address
    SocketAddr::from_str(&fc.server.bind_addr).map_err(|_| {
        ConfigError::Invalid(format!(
            "server.bind_addr: not a valid address: '{}'",
            fc.server.bind_addr
        ))
    })?;

    // SEC-03 limiter parameters (01-SKELETON decision block): positive,
    // and the trusted-proxy CIDR parses at boot (D-02 fail-fast, TM-P1-05).
    if fc.server.rate_limit_rpm == 0 {
        return Err(ConfigError::Invalid(
            "server.rate_limit_rpm: must be > 0".into(),
        ));
    }
    if fc.server.rate_limit_window_secs == 0 {
        return Err(ConfigError::Invalid(
            "server.rate_limit_window_secs: must be > 0".into(),
        ));
    }
    let trusted_proxy = match fc.server.trusted_proxy.as_deref() {
        Some(raw) => Some(raw.parse::<Cidr>().map_err(|_| {
            ConfigError::Invalid(format!(
                "server.trusted_proxy: not a valid CIDR network (e.g. 10.0.0.0/8): '{raw}'"
            ))
        })?),
        None => None,
    };

    // host: slug + IANA zone (PITFALLS 1: reject unknown zones at the boundary)
    if !valid_slug(&fc.host.slug) {
        return Err(ConfigError::Invalid(format!(
            "host.slug: must match ^[a-z0-9-]{{1,64}}$: '{}'",
            fc.host.slug
        )));
    }
    let timezone = Tz::from_str(&fc.host.timezone).map_err(|_| {
        ConfigError::Invalid(format!(
            "host.timezone: not a valid IANA timezone: '{}'",
            fc.host.timezone
        ))
    })?;

    // TM-9991-01: kmeet_host is admin-supplied and flows verbatim into
    // visitor-facing URLs — a present-but-blank value is rejected here.
    // No URL parsing: the host is the visitor's browser join target, never
    // fetched by Bookie (so no SSRF guard applies).
    if fc
        .video
        .kmeet_host
        .as_deref()
        .is_some_and(|s| s.trim().is_empty())
    {
        return Err(ConfigError::Invalid(
            "video.kmeet_host: must not be blank when set".into(),
        ));
    }

    // event types
    for (i, et) in fc.event_types.iter().enumerate() {
        let prefix = format!("event_types[{i}]");
        if !valid_slug(&et.slug) {
            return Err(ConfigError::Invalid(format!(
                "{prefix}.slug: must match ^[a-z0-9-]{{1,64}}$: '{}'",
                et.slug
            )));
        }
        if et.duration_min == 0 {
            return Err(ConfigError::Invalid(format!(
                "{prefix}.duration_min: must be > 0"
            )));
        }
        if et.slot_increment_min == 0 {
            return Err(ConfigError::Invalid(format!(
                "{prefix}.slot_increment_min: must be > 0"
            )));
        }
        if !matches!(et.video.as_str(), "jitsi" | "custom" | "kmeet" | "none") {
            return Err(ConfigError::Invalid(format!(
                "{prefix}.video: must be 'jitsi', 'custom', 'kmeet' or 'none', got '{}'",
                et.video
            )));
        }
        // custom hours are parsed and validated here; enforcement lives in the engine (02-05)
        parse_weekly(&et.hours, &format!("{prefix}.hours"))?;
    }

    let weekly = parse_weekly(&fc.availability.weekly, "availability.weekly")?;
    let date_overrides = parse_date_overrides(&fc.availability.date_overrides)?;

    // SEC-02 / TM-P2-01: every [[caldav]] URL is SSRF-checked at boot
    // (D-13). A resolved address inside the default-deny blocklist aborts
    // startup and names the entry, unless that connection opted into
    // allow_private. An UNRESOLVABLE host is a warning, not an abort: the
    // request-time check in 02-02 fail-closes (and Phase 1's own fixtures
    // use example.com hostnames that do not resolve in CI).
    for (i, cal) in fc.caldav.iter().enumerate() {
        let prefix = format!("caldav[{i}]");
        let Some(host) = crate::calendar::ssrf::url_host(&cal.url) else {
            return Err(ConfigError::Invalid(format!(
                "{prefix}.url: must be an http(s) URL: '{}'",
                cal.url
            )));
        };
        match crate::calendar::ssrf::resolve_and_check(host, cal.allow_private) {
            Ok(_) => {}
            Err(crate::calendar::ssrf::SsrfBlock::Blocked { offenders, .. }) => {
                let ranges: Vec<String> =
                    offenders.iter().map(|(_, cidr)| cidr.to_string()).collect();
                return Err(ConfigError::Invalid(format!(
                    "{prefix}.url resolves to blocked range {} — set allow_private = true only for trusted LAN calendars",
                    ranges.join(", ")
                )));
            }
            Err(crate::calendar::ssrf::SsrfBlock::Unresolvable { .. }) => {
                tracing::warn!(
                    host,
                    "caldav host did not resolve at boot — continuing; the request-time check fail-closes (D-13)"
                );
            }
        }
    }

    Ok(RuntimeConfig {
        server: ServerConfig {
            bind_addr: fc.server.bind_addr,
            base_url: fc.server.base_url,
            db_path: PathBuf::from(fc.server.db_path),
            accent_color: fc.server.accent_color,
            trusted_proxy,
            rate_limit_rpm: fc.server.rate_limit_rpm,
            rate_limit_window_secs: fc.server.rate_limit_window_secs,
        },
        admin: AdminConfig {
            username: fc.admin.username,
            password_hash: fc.admin.password_hash,
        },
        host: HostConfig {
            slug: fc.host.slug,
            display_name: fc.host.display_name,
            timezone,
            notify_email: fc.host.notify_email,
        },
        video: fc.video,
        event_types: fc.event_types,
        availability: AvailabilityConfig {
            weekly,
            date_overrides,
        },
        caldav: fc.caldav,
        calendar: fc.calendar,
        email: fc.email,
        cron: fc.cron,
    })
}

// ---------------------------------------------------------------------------
// Loading (file + env; D-02)
// ---------------------------------------------------------------------------

/// Build a [`FileConfig`] from an optional TOML file plus `BOOKIE__SECTION__KEY`
/// env overrides (env wins over file; blank env does not shadow — `ignore_empty`).
fn load_from(file: Option<&Path>) -> Result<FileConfig> {
    let mut builder = config::Config::builder();
    let path_label = match file {
        Some(p) => {
            builder = builder.add_source(File::from(p.to_path_buf()).required(true));
            p.display().to_string()
        }
        None => "<env only>".to_string(),
    };
    builder = builder.add_source(
        Environment::with_prefix("BOOKIE")
            .prefix_separator("__")
            .separator("__")
            .ignore_empty(true),
    );
    let cfg = builder.build().map_err(|_| ConfigError::Load {
        path: path_label.clone(),
        kind: ConfigLoadErrorKind::Build,
    })?;
    cfg.try_deserialize::<FileConfig>()
        .map_err(|_| ConfigError::Load {
            path: path_label,
            kind: ConfigLoadErrorKind::Deserialize,
        })
}

/// Load config from an explicit path (must exist).
pub fn load_config(path: &Path) -> Result<FileConfig> {
    if !path.exists() {
        return Err(ConfigError::Invalid(format!(
            "config file not found: {}",
            path.display()
        )));
    }
    load_from(Some(path))
}

/// D-02 default search order: `--config` path, else `./config.toml`,
/// else `/etc/bookie/config.toml`, else defaults (+ env overrides).
pub fn load_config_or_default(explicit: Option<&Path>) -> Result<FileConfig> {
    if let Some(p) = explicit {
        return load_config(p);
    }
    for candidate in [
        Path::new("./config.toml"),
        Path::new("/etc/bookie/config.toml"),
    ] {
        if candidate.exists() {
            return load_from(Some(candidate));
        }
    }
    load_from(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// cargo runs tests in parallel threads; env is process-global, so every
    /// env-mutating test holds this lock (SaussuNet `ENV_LOCK` precedent).
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("bookie-cfg-{}-{}-{}", tag, std::process::id(), {
                use std::sync::atomic::{AtomicU32, Ordering};
                static N: AtomicU32 = AtomicU32::new(0);
                N.fetch_add(1, Ordering::SeqCst)
            }));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        path
    }

    fn assert_synthetic_absent(rendered: &str, marker: &str) {
        assert!(
            !rendered.contains(marker),
            "synthetic marker leaked in rendered output"
        );
        assert!(
            !rendered.as_bytes().contains(&0xff),
            "raw non-UTF-8 byte leaked in rendered output"
        );
    }

    #[test]
    fn malformed_toml_load_error_never_leaks_synthetic_secret() {
        let _lock = ENV_LOCK.lock().unwrap();
        const MARKER: &str = "bookie-synthetic-toml-secret-08-07-9f27c1";

        let dir = tmp_dir("sanitized-toml");
        // Keep the marker on the malformed line itself: the raw TOML error
        // used to include that line in Display, Debug and the anyhow chain.
        let body = format!("[smtp]\npassword = \"{MARKER}\"\nbroken = \"{MARKER}\n");
        let path = write_file(&dir, "config.toml", &body);
        let error = load_config(&path).expect_err("malformed TOML must fail to load");
        assert!(matches!(
            &error,
            ConfigError::Load {
                kind: ConfigLoadErrorKind::Build,
                ..
            }
        ));

        let display = format!("{error}");
        let debug = format!("{error:?}");
        assert!(std::error::Error::source(&error).is_none());
        let anyhow_error = anyhow::Error::new(error).context("loading config");
        assert_eq!(
            anyhow_error.chain().count(),
            2,
            "the raw config crate error must not remain in the chain"
        );
        let chain = format!("{anyhow_error:#}");
        let anyhow_debug = format!("{anyhow_error:?}");
        assert!(chain.starts_with("loading config: failed to load config from "));
        assert!(chain.contains("(build)"));

        for rendered in [display, debug, chain, anyhow_debug] {
            assert_synthetic_absent(&rendered, MARKER);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_smtp_password_never_leaks_synthetic_bytes() {
        use std::os::unix::ffi::OsStringExt;

        const KEY: &str = "BOOKIE__SMTP__PASSWORD";
        const MARKER: &str = "bookie-synthetic-env-secret-08-07-51c8e2";

        struct EnvGuard {
            previous: Option<std::ffi::OsString>,
        }

        impl Drop for EnvGuard {
            fn drop(&mut self) {
                // SAFETY: the caller holds ENV_LOCK; restore the exact prior
                // OsString even when an assertion unwinds through this test.
                unsafe {
                    match &self.previous {
                        Some(value) => std::env::set_var("BOOKIE__SMTP__PASSWORD", value),
                        None => std::env::remove_var("BOOKIE__SMTP__PASSWORD"),
                    }
                }
            }
        }

        let _lock = ENV_LOCK.lock().unwrap();
        let _env_guard = EnvGuard {
            previous: std::env::var_os(KEY),
        };
        let mut raw = MARKER.as_bytes().to_vec();
        raw.push(0xff);
        // SAFETY: test-only, serialized behind ENV_LOCK and restored by EnvGuard.
        unsafe { std::env::set_var(KEY, std::ffi::OsString::from_vec(raw)) };

        let dir = tmp_dir("sanitized-env");
        let path = write_file(&dir, "config.toml", "");
        let result = load_config(&path);
        // config 0.15.27 (the locked version) rejects non-Unicode env values
        // in builder.build. If a future crate accepts the value instead, the
        // tolerant SMTP parsing must still keep it out of FileConfig's Debug.
        match result {
            Err(error) => {
                assert!(matches!(
                    &error,
                    ConfigError::Load {
                        kind: ConfigLoadErrorKind::Build,
                        ..
                    }
                ));
                let display = format!("{error}");
                let debug = format!("{error:?}");
                assert!(std::error::Error::source(&error).is_none());
                let anyhow_error = anyhow::Error::new(error).context("loading config");
                assert_eq!(anyhow_error.chain().count(), 2);
                let chain = format!("{anyhow_error:#}");
                let anyhow_debug = format!("{anyhow_error:?}");
                for rendered in [display, debug, chain, anyhow_debug] {
                    assert_synthetic_absent(&rendered, MARKER);
                }
            }
            Ok(fc) => {
                let debug = format!("{fc:?}");
                assert_synthetic_absent(&debug, MARKER);
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rate_limit_defaults_and_trusted_proxy_validation() {
        // 01-SKELETON decision block: 30 req / 60 s by default.
        let rt = resolve(FileConfig::default()).expect("empty config resolves");
        assert_eq!(rt.server.rate_limit_rpm, 30);
        assert_eq!(rt.server.rate_limit_window_secs, 60);
        assert_eq!(rt.server.trusted_proxy, None);

        // valid CIDR parses into an IpNet (used by the limiter's XFF rule)
        let mut fc = FileConfig::default();
        fc.server.trusted_proxy = Some("10.0.0.0/8".into());
        let rt = resolve(fc).expect("valid CIDR resolves");
        assert_eq!(
            rt.server.trusted_proxy.unwrap().to_string(),
            "10.0.0.0/8",
            "trusted_proxy must parse to a CIDR network"
        );

        // invalid CIDR fails fast and names the key (D-02)
        let mut fc = FileConfig::default();
        fc.server.trusted_proxy = Some("not-a-cidr".into());
        let err = resolve(fc).expect_err("bogus CIDR must fail resolve");
        let msg = err.to_string();
        assert!(msg.contains("server.trusted_proxy"), "{msg}");
        assert!(msg.contains("not-a-cidr"), "{msg}");

        // zero limiter parameters are rejected naming the key
        let mut fc = FileConfig::default();
        fc.server.rate_limit_rpm = 0;
        let err = resolve(fc).expect_err("zero rpm must fail resolve");
        assert!(err.to_string().contains("server.rate_limit_rpm"), "{err}");
        let mut fc = FileConfig::default();
        fc.server.rate_limit_window_secs = 0;
        let err = resolve(fc).expect_err("zero window must fail resolve");
        assert!(
            err.to_string().contains("server.rate_limit_window_secs"),
            "{err}"
        );
    }

    #[test]
    fn missing_sections_parse_to_defaults() {
        let _lock = ENV_LOCK.lock().unwrap();
        let rt = resolve(FileConfig::default()).expect("empty config resolves");
        assert_eq!(rt.server.bind_addr, "127.0.0.1:3000");
        assert_eq!(rt.host.timezone.to_string(), "UTC");
        assert_eq!(rt.event_types.len(), 0);
        // empty file parses identically
        let dir = tmp_dir("empty");
        let path = write_file(&dir, "config.toml", "");
        let rt2 = resolve(load_config(&path).unwrap()).expect("empty file resolves");
        assert_eq!(rt2.server.bind_addr, rt.server.bind_addr);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn env_wins_over_file() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tmp_dir("envwin");
        let path = write_file(
            &dir,
            "config.toml",
            "[server]\nbind_addr = \"127.0.0.1:1111\"\n",
        );
        // SAFETY: test-only, serialized behind ENV_LOCK.
        unsafe { std::env::set_var("BOOKIE__SERVER__BIND_ADDR", "127.0.0.1:9999") };
        let rt = resolve(load_config(&path).unwrap()).expect("env override resolves");
        unsafe { std::env::remove_var("BOOKIE__SERVER__BIND_ADDR") };
        assert_eq!(
            rt.server.bind_addr, "127.0.0.1:9999",
            "env must win over file"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn blank_env_does_not_shadow_file() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tmp_dir("blankenv");
        let path = write_file(
            &dir,
            "config.toml",
            "[server]\nbind_addr = \"127.0.0.1:2222\"\n",
        );
        // SAFETY: test-only, serialized behind ENV_LOCK.
        unsafe { std::env::set_var("BOOKIE__SERVER__BIND_ADDR", "") };
        let rt = resolve(load_config(&path).unwrap()).expect("blank env resolves");
        unsafe { std::env::remove_var("BOOKIE__SERVER__BIND_ADDR") };
        assert_eq!(
            rt.server.bind_addr, "127.0.0.1:2222",
            "set-but-blank env must not shadow the file value"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unknown_iana_zone_rejected_naming_key() {
        let mut fc = FileConfig::default();
        fc.host.timezone = "Mars/Olympus_Mons".into();
        let err = resolve(fc).expect_err("bogus zone must fail resolve");
        let msg = err.to_string();
        assert!(
            msg.contains("host.timezone"),
            "error must name the key: {msg}"
        );
        assert!(
            msg.contains("Mars/Olympus_Mons"),
            "error must name the value: {msg}"
        );
    }

    #[test]
    fn invalid_slug_rejected_naming_key() {
        let mut fc = FileConfig::default();
        fc.event_types.push(EventTypeDef {
            slug: "Bad Slug!".into(),
            title: "T".into(),
            ..Default::default()
        });
        let err = resolve(fc).expect_err("bad slug must fail resolve");
        assert!(err.to_string().contains("event_types[0].slug"), "{}", err);
    }

    #[test]
    fn zero_duration_rejected_naming_key() {
        let mut fc = FileConfig::default();
        fc.event_types.push(EventTypeDef {
            slug: "call".into(),
            duration_min: 0,
            ..Default::default()
        });
        let err = resolve(fc).expect_err("zero duration must fail resolve");
        assert!(
            err.to_string().contains("event_types[0].duration_min"),
            "{}",
            err
        );
    }

    #[test]
    fn video_vocab_locked() {
        let mut fc = FileConfig::default();
        fc.event_types.push(EventTypeDef {
            slug: "call".into(),
            video: "zoom".into(),
            ..Default::default()
        });
        let err = resolve(fc).expect_err("unknown video mode must fail resolve");
        assert!(err.to_string().contains("event_types[0].video"), "{}", err);
        // valid vocab passes
        let mut fc = FileConfig::default();
        fc.event_types.push(EventTypeDef {
            slug: "call".into(),
            video: "jitsi".into(),
            ..Default::default()
        });
        resolve(fc).expect("jitsi is valid vocab");
    }

    #[test]
    fn kmeet_mode_accepted() {
        // D-15: kmeet joins the D-09 vocabulary as a fourth mode.
        let mut fc = FileConfig::default();
        fc.event_types.push(EventTypeDef {
            slug: "call".into(),
            video: "kmeet".into(),
            ..Default::default()
        });
        let rt = resolve(fc).expect("kmeet is valid video vocab");
        assert_eq!(rt.event_types[0].video, "kmeet");
    }

    #[test]
    fn kmeet_host_env_override() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tmp_dir("kmeethost");
        let path = write_file(&dir, "config.toml", "");
        // Without the env var the config layer stores no host; the
        // generation-time default (kmeet.infomaniak.com) lives in
        // src/video.rs, not config (D-15: config stores intent only).
        let rt = resolve(load_config(&path).unwrap()).expect("default config resolves");
        assert_eq!(
            rt.video.kmeet_host, None,
            "unset kmeet_host must default to None at the config layer"
        );
        // SAFETY: test-only, serialized behind ENV_LOCK.
        unsafe { std::env::set_var("BOOKIE__VIDEO__KMEET_HOST", "kmeet.example.org") };
        let rt = resolve(load_config(&path).unwrap()).expect("env override resolves");
        unsafe { std::env::remove_var("BOOKIE__VIDEO__KMEET_HOST") };
        assert_eq!(
            rt.video.kmeet_host.as_deref(),
            Some("kmeet.example.org"),
            "BOOKIE__VIDEO__KMEET_HOST must reach the config boundary"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn kmeet_host_blank_rejected() {
        // TM-9991-01: a present-but-blank admin-supplied host would flow
        // verbatim into visitor-facing URLs — reject at the boundary.
        let mut fc = FileConfig::default();
        fc.video.kmeet_host = Some(String::new());
        let err = resolve(fc).expect_err("blank kmeet_host must fail resolve");
        assert!(
            err.to_string().contains("video.kmeet_host"),
            "error must name the key: {err}"
        );
    }

    #[test]
    fn secret_string_debug_never_leaks_hash() {
        let mut fc = FileConfig::default();
        fc.admin.password_hash = SecretString::new("$argon2id$leaky-secret-value".into());
        let rt = resolve(fc).unwrap();
        let dbg = format!("{rt:?}");
        assert!(
            !dbg.contains("leaky-secret-value"),
            "Debug leaked the hash: {dbg}"
        );
        assert!(dbg.contains("***"), "Debug must render ***: {dbg}");
    }

    #[test]
    fn admin_username_parses_and_absent_stays_blank_fail_closed() {
        // Username+password lot: an absent username stays blank, which
        // disables admin login (fail closed) — old password-only configs
        // must not stay accessible. ENV_LOCK: env-mutating tests run
        // concurrently and env is process-global.
        let _lock = ENV_LOCK.lock().unwrap();
        let rt = resolve(FileConfig::default()).expect("empty config resolves");
        assert!(
            rt.admin.username.is_empty(),
            "absent [admin].username must stay blank (fail closed)"
        );

        let dir = tmp_dir("adminuser");
        let path = write_file(&dir, "config.toml", "[admin]\nusername = \"root\"\n");
        let rt = resolve(load_config(&path).unwrap()).expect("admin username resolves");
        assert_eq!(rt.admin.username, "root");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn weekly_hours_parse_and_validate() {
        let dir = tmp_dir("weekly");
        let path = write_file(
            &dir,
            "config.toml",
            "[host]\ntimezone = \"Europe/Paris\"\n\n[[availability.weekly]]\nday = \"monday\"\nstart = \"09:00\"\nend = \"17:00\"\n",
        );
        let rt = resolve(load_config(&path).unwrap()).unwrap();
        assert_eq!(rt.availability.weekly.len(), 1);
        assert_eq!(rt.availability.weekly[0].day_of_week, 0, "monday = 0");
        assert_eq!(rt.availability.weekly[0].start_min, 9 * 60);
        assert_eq!(rt.availability.weekly[0].end_min, 17 * 60);
        // bad day name names the key
        let path2 = write_file(
            &dir,
            "bad.toml",
            "[[availability.weekly]]\nday = \"funday\"\nstart = \"09:00\"\nend = \"17:00\"\n",
        );
        let err = resolve(load_config(&path2).unwrap()).expect_err("bad day must fail");
        assert!(
            err.to_string().contains("availability.weekly[0].day"),
            "{}",
            err
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn full_d01_sections_parse_when_absent_and_present() {
        // every D-01 section present, including inert [smtp]/[[caldav]]
        let dir = tmp_dir("full");
        let path = write_file(
            &dir,
            "config.toml",
            r##"
[server]
bind_addr = "0.0.0.0:8080"
base_url = "https://book.example.com"
db_path = "/var/lib/bookie/bookie.db"
accent_color = "#ff0055"
trusted_proxy = "10.0.0.0/8"

[admin]
password_hash = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$fake"

[host]
slug = "alice"
display_name = "Alice Example"
timezone = "Europe/Paris"
notify_email = "ops@example.com"

[[event_types]]
slug = "30min"
title = "30 Minute Meeting"
description = "A quick call"
duration_min = 30
slot_increment_min = 15
video = "jitsi"
buffer_before_min = 5
min_notice_min = 60
booking_window_days = 30

[availability]
[[availability.weekly]]
day = "monday"
start = "09:00"
end = "17:00"

[smtp]
host = "smtp.example.com"
port = 587
username = "book@example.com"
password = "smtp-secret"
from = "book@example.com"

[cron]
secret = "***"

[[caldav]]
url = "https://caldav.example.com/dav/"
username = "alice"
password = "caldav-secret"
"##,
        );
        let fc = load_config(&path).unwrap();
        let rt = resolve(fc.clone()).expect("full config resolves");
        assert_eq!(rt.host.slug, "alice");
        assert_eq!(rt.event_types[0].slug, "30min");
        assert_eq!(rt.caldav.len(), 1);
        // inert secrets must not ride Debug either (TM-P1-05)
        let dbg = format!("{rt:?}");
        assert!(!dbg.contains("smtp-secret"), "Debug leaked smtp password");
        assert!(
            !dbg.contains("caldav-secret"),
            "Debug leaked caldav password"
        );
        assert!(!dbg.contains("fake"), "Debug leaked admin hash");
        // 04-03 / TM-P4-08: the cron secret must not ride Debug on EITHER
        // config shape (SecretString *** pattern holds for the new section).
        let fc_dbg = format!("{fc:?}");
        assert!(
            !fc_dbg.contains("cron-plaintext-secret") && !dbg.contains("cron-plaintext-secret"),
            "Debug leaked the cron secret"
        );
        assert!(dbg.contains("***"), "Debug must render ***: {dbg}");
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── 04-03: [email] / [cron] / notify_email config surface ────────────

    /// Full TOML with every new field present → RuntimeConfig matches.
    #[test]
    fn email_cron_sections_full_parse() {
        // ENV_LOCK: the env-override test below sets BOOKIE__HOST__* /
        // BOOKIE__EMAIL__* / BOOKIE__CRON__* process-wide; env is global.
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tmp_dir("emailfull");
        let path = write_file(
            &dir,
            "config.toml",
            r##"
[host]
slug = "alice"
display_name = "Alice"
timezone = "UTC"
notify_email = "ops@example.com"

[email]
template_dir = "/srv/bookie/templates"

[email.confirmation]
enabled = true

[email.reminder]
enabled = false

[email.cancellation]
enabled = true

[email.reschedule]
enabled = false

[cron]
secret = "***"
"##,
        );
        let rt = resolve(load_config(&path).unwrap()).expect("full email/cron config resolves");
        assert_eq!(rt.host.notify_email.as_deref(), Some("ops@example.com"));
        assert_eq!(
            rt.email.template_dir,
            Some(PathBuf::from("/srv/bookie/templates"))
        );
        assert!(rt.email.confirmation.enabled);
        assert!(!rt.email.reminder.enabled);
        assert!(rt.email.cancellation.enabled);
        assert!(!rt.email.reschedule.enabled);
        assert!(
            !rt.cron.secret.is_empty(),
            "cron secret must be carried through"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Old-style TOML WITHOUT [email]/[cron]/notify_email → defaults: all
    /// kinds enabled (PD-39), template_dir None, cron secret unset,
    /// notify_email None. Backward compatibility is proven here.
    #[test]
    fn email_cron_sections_absent_defaults() {
        // ENV_LOCK: see email_cron_sections_full_parse.
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tmp_dir("emailmin");
        let path = write_file(
            &dir,
            "config.toml",
            "[host]\nslug = \"alice\"\ndisplay_name = \"Alice\"\ntimezone = \"UTC\"\n",
        );
        let rt = resolve(load_config(&path).unwrap()).expect("old-style config resolves");
        assert_eq!(rt.host.notify_email, None);
        assert_eq!(rt.email.template_dir, None);
        assert!(
            rt.email.confirmation.enabled,
            "PD-39: kinds default enabled"
        );
        assert!(rt.email.reminder.enabled);
        assert!(rt.email.cancellation.enabled);
        assert!(rt.email.reschedule.enabled);
        assert!(
            rt.cron.secret.is_empty(),
            "absent [cron].secret must stay unset (D-25: 04-06 answers 503)"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Env overrides reach the new sections through the shipped
    /// BOOKIE__SECTION__KEY pattern (D-25's named variable).
    #[test]
    fn email_cron_env_overrides() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tmp_dir("emailenv");
        let path = write_file(&dir, "config.toml", "");
        // SAFETY: test-only, serialized behind ENV_LOCK.
        unsafe {
            std::env::set_var("BOOKIE__CRON__SECRET", "env-cron-secret");
            std::env::set_var("BOOKIE__HOST__NOTIFY_EMAIL", "env-ops@example.com");
            std::env::set_var("BOOKIE__EMAIL__TEMPLATE_DIR", "/tmp/env-templates");
        }
        let rt = resolve(load_config(&path).unwrap()).expect("env overrides resolve");
        unsafe {
            std::env::remove_var("BOOKIE__CRON__SECRET");
            std::env::remove_var("BOOKIE__HOST__NOTIFY_EMAIL");
            std::env::remove_var("BOOKIE__EMAIL__TEMPLATE_DIR");
        }
        assert!(!rt.cron.secret.is_empty(), "BOOKIE__CRON__SECRET must land");
        assert_eq!(
            rt.host.notify_email.as_deref(),
            Some("env-ops@example.com"),
            "BOOKIE__HOST__NOTIFY_EMAIL must land"
        );
        assert_eq!(
            rt.email.template_dir,
            Some(PathBuf::from("/tmp/env-templates")),
            "BOOKIE__EMAIL__TEMPLATE_DIR must land"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
