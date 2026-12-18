//! 05-03 (D-28) acceptance tests: the `[calendar] write_to` selector and
//! the boot write-back selection over DISCOVERED calendars.
//!
//! The selector is config-only: it matches a discovered calendar by URL
//! substring or display_name equality (case-insensitive, mirroring the
//! `exclude_calendars`/`excluded_by_list` precedent) and NEVER invents a
//! request target (SEC-02/SSRF — `write_to` stays out of every request
//! path). Fail-safe (D-28): exactly one match ⇒ `write_back = 1` on that
//! row; zero or more-than-one ⇒ write-back disabled for the WHOLE boot
//! (every row 0) with a counts-only warn. The booking flow is never
//! blocked by calendar config.
//!
//! All fixture values are neutral placeholders — never real credentials.

mod common;

use bookie::config::{CaldavSection, FileConfig, resolve};
use bookie::db::{Store, models};
use bookie::secrets::SecretString;

/// Parse a TOML string into a `FileConfig` with the FILE source only — no
/// Environment layer, so no `BOOKIE__*` env is read and no ENV_LOCK is
/// needed (the plan's pitfall note: "prefer pure FileConfig
/// deserialization"). Mirrors `config::load_from`'s file-source path.
fn parse_file_config(toml_body: &str) -> FileConfig {
    let cfg = config::Config::builder()
        .add_source(config::File::from_str(toml_body, config::FileFormat::Toml))
        .build()
        .expect("TOML builds");
    cfg.try_deserialize::<FileConfig>()
        .expect("FileConfig deserializes")
}

// ── Task 1: `[calendar]` section config parsing ───────────────────────────

/// D-28: an absent `[calendar]` section is legal — serde-default lands
/// `write_to = None` (write-back stays disabled; every existing config
/// file still parses UNCHANGED).
#[test]
fn absent_section_defaults_to_none() {
    // A config WITHOUT [calendar] must parse exactly as before 05-03.
    let fc = parse_file_config(
        r#"
[server]
bind_addr = "127.0.0.1:3000"

[host]
slug = "host"
display_name = "Fixture Host"
timezone = "UTC"
"#,
    );
    assert!(
        fc.calendar.write_to.is_none(),
        "absent [calendar] must default to write_to = None, got {:?}",
        fc.calendar.write_to
    );
    // resolve() carries the section through untouched (no secrets, no
    // validation needed) — the RuntimeConfig side defaults the same way.
    let rt = resolve(fc).expect("config without [calendar] resolves");
    assert!(rt.calendar.write_to.is_none());
}

/// D-28: `write_to` parses when the section is present and survives
/// resolve() verbatim (the selector is data, not a secret).
#[test]
fn write_to_parses() {
    let fc = parse_file_config(
        r#"
[calendar]
write_to = "Work"
"#,
    );
    assert_eq!(
        fc.calendar.write_to.as_deref(),
        Some("Work"),
        "[calendar] write_to must parse"
    );
    let rt = resolve(fc).expect("config with [calendar] resolves");
    assert_eq!(
        rt.calendar.write_to.as_deref(),
        Some("Work"),
        "resolve() must carry write_to through untouched"
    );
}

// ── Task 2: boot write-back selection over persisted calendars rows ───────
//
// The tests drive `select_write_back_target` — the exact helper the boot
// seeder chain calls after `seed_calendars_from_config` — over calendars
// rows seeded through the real config→DB chain (seed_caldav_connections →
// seed_calendars_for_connection), so the selection sees persisted state,
// not in-memory fixtures. No env layer is touched (pure Store + models),
// so the shared ENV_LOCK mutex is NOT needed here.

/// Seed one CalDAV connection + its discovered calendars rows — the same
/// chain boot runs (config → calendar_connections → calendars) — so the
/// selection helper operates on persisted rows exactly like production.
async fn seed_connection_with(store: &Store, base_url: &str, discovered: &[(&str, Option<&str>)]) {
    let secret = "fixture-secret";
    let cal = CaldavSection {
        url: base_url.into(),
        username: "fixture-user".into(),
        password: SecretString::new(secret.into()),
        allow_private: false,
        exclude_calendars: vec![],
    };
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&cal))
        .await
        .expect("seed connection");
    let conn_id = models::connection_id_for(store.pool(), base_url, "fixture-user")
        .await
        .expect("connection_id_for")
        .expect("connection row exists");
    let owned: Vec<(String, Option<String>)> = discovered
        .iter()
        .map(|(url, name)| (url.to_string(), name.map(str::to_string)))
        .collect();
    models::seed_calendars_for_connection(store.pool(), conn_id, &owned, &[])
        .await
        .expect("seed calendars");
}

/// (url, write_back) for every calendars row, ordered by url — the
/// selection is asserted via the persisted flag state (TM-P5-07s:
/// log-visible state through flagged-row counts, never log strings).
async fn write_back_rows(store: &Store) -> Vec<(String, i64)> {
    sqlx::query_as("SELECT url, write_back FROM calendars ORDER BY url")
        .fetch_all(store.pool())
        .await
        .expect("select rows")
}

/// D-28: exactly one URL-substring match ⇒ that row alone gets
/// write_back = 1. The Work row's display_name ("Office") deliberately
/// does NOT match the needle — only its URL does — so this pins the
/// URL-substring arm of the matcher.
#[tokio::test]
async fn one_url_substring_match_flags_that_row() {
    let store = Store::connect_memory().await.unwrap();
    seed_connection_with(
        &store,
        "https://caldav.example.com/dav/",
        &[
            ("https://caldav.example.com/dav/work/", Some("Office")),
            ("https://caldav.example.com/dav/personal/", Some("Personal")),
        ],
    )
    .await;
    bookie::select_write_back_target(&store, Some("work"))
        .await
        .expect("selection must not fail");
    assert_eq!(
        models::write_back_count(store.pool()).await.unwrap(),
        1,
        "exactly one row may carry write_back = 1"
    );
    let rows = write_back_rows(&store).await;
    assert_eq!(
        rows,
        vec![
            ("https://caldav.example.com/dav/personal/".to_string(), 0),
            ("https://caldav.example.com/dav/work/".to_string(), 1),
        ],
        "only the URL-substring match is flagged"
    );
}

/// D-28: display_name matching is case-insensitive equality — "WORK"
/// flags the "Work" row. Its URL deliberately does NOT contain the
/// needle, so this pins the display_name arm.
#[tokio::test]
async fn one_display_name_match_case_insensitive() {
    let store = Store::connect_memory().await.unwrap();
    seed_connection_with(
        &store,
        "https://caldav.example.com/dav/",
        &[
            ("https://caldav.example.com/dav/primary/", Some("Work")),
            (
                "https://caldav.example.com/dav/secondary/",
                Some("Personal"),
            ),
        ],
    )
    .await;
    bookie::select_write_back_target(&store, Some("WORK"))
        .await
        .expect("selection must not fail");
    let rows = write_back_rows(&store).await;
    assert_eq!(
        rows,
        vec![
            ("https://caldav.example.com/dav/primary/".to_string(), 1),
            ("https://caldav.example.com/dav/secondary/".to_string(), 0),
        ],
        "case-insensitive display_name equality flags the Work row"
    );
}

/// D-28 fail-safe: zero matches ⇒ write-back stays disabled for the
/// whole boot (every row 0), no panic — the selector simply selects
/// nothing. Booking-side config is untouched (the helper only ever
/// writes the write_back flag column).
#[tokio::test]
async fn zero_matches_disables_writeback() {
    let store = Store::connect_memory().await.unwrap();
    seed_connection_with(
        &store,
        "https://caldav.example.com/dav/",
        &[
            ("https://caldav.example.com/dav/work/", Some("Work")),
            ("https://caldav.example.com/dav/personal/", Some("Personal")),
        ],
    )
    .await;
    bookie::select_write_back_target(&store, Some("nowhere"))
        .await
        .expect("zero matches must warn-and-continue, not fail");
    assert_eq!(
        models::write_back_count(store.pool()).await.unwrap(),
        0,
        "zero matches ⇒ write_back_count = 0"
    );
    let rows = write_back_rows(&store).await;
    assert!(
        rows.iter().all(|(_, flag)| *flag == 0),
        "every row must stay 0 when write_to matches nothing: {rows:?}"
    );
}

/// D-28 fail-safe (global, TM-P5-06s): TWO connections each contribute
/// one matching calendar ⇒ the count is global across connections, so
/// write-back is disabled for the WHOLE boot — every row 0, never a
/// coin-flip pick between the two matches.
#[tokio::test]
async fn two_matches_disable_globally() {
    let store = Store::connect_memory().await.unwrap();
    seed_connection_with(
        &store,
        "https://caldav.example.com/dav/",
        &[("https://caldav.example.com/dav/work/", Some("Work"))],
    )
    .await;
    seed_connection_with(
        &store,
        "https://other.example.com/dav/",
        &[("https://other.example.com/dav/work-main/", Some("Main"))],
    )
    .await;
    bookie::select_write_back_target(&store, Some("work"))
        .await
        .expect("selection must not fail");
    let rows = write_back_rows(&store).await;
    assert_eq!(rows.len(), 2, "both discovered rows exist");
    assert!(
        rows.iter().all(|(_, flag)| *flag == 0),
        ">1 match disables write-back GLOBALLY (all rows 0): {rows:?}"
    );
    assert_eq!(
        models::write_back_count(store.pool()).await.unwrap(),
        0,
        "the global guard resets every row"
    );
}

/// CR-04: disabled connections must not contribute write-back targets or
/// inflate the exactly-one gate. Discovered rows may remain, but runtime
/// selection and counting must use enabled connections only.
#[tokio::test]
async fn disabled_connections_are_excluded_from_writeback_targets() {
    let store = Store::connect_memory().await.unwrap();
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, enabled) VALUES \
         ('https://disabled.example.com/dav/', 'fixture', 1), \
         ('https://enabled.example.com/dav/', 'fixture', 1)",
    )
    .execute(store.pool())
    .await
    .expect("seed connections");
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name, write_back) VALUES \
         (1, 'https://disabled.example.com/dav/work/', 'Disabled', 1), \
         (2, 'https://enabled.example.com/dav/personal/', 'Enabled', 1)",
    )
    .execute(store.pool())
    .await
    .expect("seed calendars");
    sqlx::query("UPDATE calendar_connections SET enabled = 0 WHERE base_url LIKE 'https://disabled.example.com/%'")
        .execute(store.pool())
        .await
        .expect("disable connection");

    assert_eq!(
        models::write_back_count(store.pool()).await.unwrap(),
        1,
        "disabled targets must not count toward the exactly-one gate"
    );
    let targets = models::write_back_calendars(store.pool()).await.unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].1, "https://enabled.example.com/dav/personal/");
}

/// TM-P5-02s (SSRF): a write_to value naming a host that was never
/// discovered flags NOTHING — the selector only picks among calendars
/// already seeded from [[caldav]] connections (which passed the
/// Phase-2 SSRF gate); it never invents a request target.
#[tokio::test]
async fn write_to_naming_unknown_host_flags_nothing() {
    let store = Store::connect_memory().await.unwrap();
    seed_connection_with(
        &store,
        "https://caldav.example.com/dav/",
        &[
            ("https://caldav.example.com/dav/work/", Some("Work")),
            ("https://caldav.example.com/dav/personal/", Some("Personal")),
        ],
    )
    .await;
    bookie::select_write_back_target(&store, Some("attacker.example.net"))
        .await
        .expect("selection must not fail");
    assert_eq!(
        models::write_back_count(store.pool()).await.unwrap(),
        0,
        "a write_to naming an undiscovered host must flag zero rows"
    );
    let rows = write_back_rows(&store).await;
    assert!(
        rows.iter().all(|(_, flag)| *flag == 0),
        "the selector never invents hosts — every row stays 0: {rows:?}"
    );
}
