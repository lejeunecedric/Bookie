//! 02-02 Task 2 — CalDAV discovery chain + `bookie caldav-test` CLI.
//!
//! Every fixture is hand-written DAV XML served by an in-process wiremock
//! server. No real servers, no real credentials: the password below is a
//! neutral fixture value and the CLI tests assert it is NEVER echoed.

use std::time::Duration;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use bookie::calendar::discovery::{StepStatus, discover, discover_with_timeouts};
use bookie::secrets::SecretString;

/// Neutral fixture credential — deliberately not a real-looking secret.
const USER: &str = "alice";
const PASS: &str = "***";

fn secret() -> SecretString {
    SecretString::new(PASS.to_string())
}

// ---------------------------------------------------------------------------
// Hand-written DAV XML fixtures (neutral values, explicit namespaces).
// ---------------------------------------------------------------------------

fn principal_207() -> String {
    r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
  <d:response>
    <d:href>/remote.php/dav/</d:href>
    <d:propstat>
      <d:prop>
        <d:current-user-principal>
          <d:principal>
            <d:href>/remote.php/dav/principals/users/alice/</d:href>
          </d:principal>
        </d:current-user-principal>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#
        .to_string()
}

fn home_set_207(home_href: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
  <d:response>
    <d:href>/remote.php/dav/principals/users/alice/</d:href>
    <d:propstat>
      <d:prop>
        <d:calendar-home-set>
          <d:href>{home_href}</d:href>
        </d:calendar-home-set>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#
    )
}

/// Depth-1 listing of the calendar home: the home collection itself (not a
/// calendar), one real VEVENT calendar, and one non-VEVENT (VJOURNAL)
/// collection that MUST be filtered out.
fn calendar_list_207() -> String {
    r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response>
    <d:href>/remote.php/dav/calendars/alice/</d:href>
    <d:propstat>
      <d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
  <d:response>
    <d:href>/remote.php/dav/calendars/alice/work/</d:href>
    <d:propstat>
      <d:prop>
        <d:getdisplayname>Work</d:getdisplayname>
        <d:resourcetype><d:collection/><d:calendar/></d:resourcetype>
        <c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
  <d:response>
    <d:href>/remote.php/dav/calendars/alice/birthdays/</d:href>
    <d:propstat>
      <d:prop>
        <d:getdisplayname>Birthdays</d:getdisplayname>
        <d:resourcetype><d:collection/><d:calendar/></d:resourcetype>
        <c:supported-calendar-component-set><c:comp name="VJOURNAL"/></c:supported-calendar-component-set>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#
        .to_string()
}

fn report_set_207() -> String {
    r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
  <d:response>
    <d:href>/remote.php/dav/calendars/alice/work/</d:href>
    <d:propstat>
      <d:prop>
        <d:supported-report-set>
          <d:supported-report><d:report><d:calendar-query/></d:report></d:supported-report>
          <d:supported-report><d:report><d:free-busy-query/></d:report></d:supported-report>
        </d:supported-report>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#
        .to_string()
}

// ---------------------------------------------------------------------------
// Fixture wiring.
// ---------------------------------------------------------------------------

/// The full happy chain across two mocked hosts: server A answers
/// well-known/principal/home-set, and the home-set href points at a DIFFERENT
/// host (`localhost:<port_b>`) which serves the calendar list + report set.
/// Mirrors the iCloud cross-host calendar-home pattern.
async fn setup_happy_chain() -> (MockServer, MockServer, String) {
    let server_a = MockServer::start().await;
    let server_b = MockServer::start().await;
    let port_a = server_a.address().port();
    let port_b = server_b.address().port();
    // Cross-host home: a different host string than server A's 127.0.0.1.
    let home_url = format!("http://localhost:{port_b}/remote.php/dav/calendars/alice/");

    // Server A — well-known 301 (same host) -> /remote.php/dav/
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/remote.php/dav/"))
        .mount(&server_a)
        .await;
    // Server A — principal PROPFIND (Depth 0).
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(principal_207()))
        .mount(&server_a)
        .await;
    // Server A — home-set PROPFIND, href on the cross-host server B.
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/principals/users/alice/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(home_set_207(&home_url)))
        .mount(&server_a)
        .await;
    // Server B — Depth-1 calendar list (one non-VEVENT collection to filter).
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/calendars/alice/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(calendar_list_207()))
        .mount(&server_b)
        .await;
    // Server B — report-set capability probe on the work calendar.
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/calendars/alice/work/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(report_set_207()))
        .mount(&server_b)
        .await;

    let base = format!("http://127.0.0.1:{port_a}/");
    (server_a, server_b, base)
}

fn write_config(url: &str, allow_private: bool) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "bookie_caldav_test_{}_{}.toml",
        std::process::id(),
        n
    ));
    std::fs::write(
        &path,
        format!(
            "[[caldav]]\nurl = \"{url}\"\nusername = \"{USER}\"\npassword = \"{PASS}\"\nallow_private = {allow_private}\n"
        ),
    )
    .expect("write temp config");
    path
}

fn run_caldav_test(config: &std::path::Path) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_bookie"))
        .args(["caldav-test", "--config", config.to_str().unwrap()])
        .output()
        .expect("run bookie caldav-test")
}

fn step<'a>(
    results: &'a [bookie::calendar::discovery::StepResult],
    name: &str,
) -> &'a bookie::calendar::discovery::StepResult {
    results
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("step '{name}' not found in {results:?}"))
}

// ---------------------------------------------------------------------------
// Task 2 acceptance tests.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn happy_chain_all_steps_ok() {
    let (_a, _b, base) = setup_happy_chain().await;
    let results = discover(&base, USER, &secret(), true).await;
    let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "normalize",
            "well-known",
            "principal",
            "calendar-home",
            "calendars",
            "report-set"
        ],
        "unexpected step sequence"
    );
    for r in &results {
        assert_eq!(
            r.status,
            StepStatus::Ok,
            "step {} ({}) should be Ok, got {:?}: {}",
            r.step,
            r.name,
            r.status,
            r.detail
        );
    }
}

#[tokio::test]
async fn non_vevent_collection_filtered_out() {
    let (_a, _b, base) = setup_happy_chain().await;
    let results = discover(&base, USER, &secret(), true).await;
    let cal = step(&results, "calendars");
    assert_eq!(cal.status, StepStatus::Ok, "detail: {}", cal.detail);
    assert!(
        cal.detail.contains("/work/"),
        "VEVENT calendar must be listed: {}",
        cal.detail
    );
    assert!(
        !cal.detail.contains("/birthdays/"),
        "non-VEVENT (VJOURNAL) collection must be filtered out: {}",
        cal.detail
    );
}

#[tokio::test]
async fn cross_host_home_href_resolved_against_answering_url() {
    let (_a, _b, base) = setup_happy_chain().await;
    let results = discover(&base, USER, &secret(), true).await;
    let home = step(&results, "calendar-home");
    assert_eq!(home.status, StepStatus::Ok, "detail: {}", home.detail);
    let resolved = home
        .resolved_url
        .as_deref()
        .expect("calendar-home step must carry a resolved_url");
    assert!(
        resolved.contains("localhost"),
        "home-set href must resolve to the cross-host home URL, got {resolved}"
    );
    // The chain must continue onto the cross-host home and list calendars.
    let cal = step(&results, "calendars");
    assert_eq!(
        cal.status,
        StepStatus::Ok,
        "calendar list on the cross-host home should succeed: {}",
        cal.detail
    );
}

#[tokio::test]
async fn auth_401_at_principal_maps_to_auth_failed() {
    let server = MockServer::start().await;
    let base = format!("http://127.0.0.1:{}/", server.address().port());
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/remote.php/dav/"))
        .mount(&server)
        .await;
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let results = discover(&base, USER, &secret(), true).await;
    let principal = step(&results, "principal");
    assert_eq!(
        principal.status,
        StepStatus::AuthFailed,
        "401 at principal must map to AuthFailed, got {:?}: {}",
        principal.status,
        principal.detail
    );
}

#[tokio::test]
async fn server_quirk_405_at_principal_maps_to_server_quirk() {
    let server = MockServer::start().await;
    let base = format!("http://127.0.0.1:{}/", server.address().port());
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/remote.php/dav/"))
        .mount(&server)
        .await;
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/"))
        .respond_with(ResponseTemplate::new(405))
        .mount(&server)
        .await;
    let results = discover(&base, USER, &secret(), true).await;
    let principal = step(&results, "principal");
    assert_eq!(
        principal.status,
        StepStatus::ServerQuirk,
        "405 at principal must map to ServerQuirk, got {:?}: {}",
        principal.status,
        principal.detail
    );
}

#[tokio::test]
async fn forbidden_at_home_maps_to_forbidden() {
    let server = MockServer::start().await;
    let base = format!("http://127.0.0.1:{}/", server.address().port());
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/remote.php/dav/"))
        .mount(&server)
        .await;
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(principal_207()))
        .mount(&server)
        .await;
    Mock::given(method("PROPFIND"))
        .and(path("/remote.php/dav/principals/users/alice/"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let results = discover(&base, USER, &secret(), true).await;
    let home = step(&results, "calendar-home");
    assert_eq!(
        home.status,
        StepStatus::Forbidden,
        "403 at calendar-home must map to Forbidden, got {:?}: {}",
        home.status,
        home.detail
    );
}

#[tokio::test]
async fn well_known_404_uses_endpoint_escape_hatch() {
    let server = MockServer::start().await;
    let base = format!("http://127.0.0.1:{}/", server.address().port());
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    // Escape hatch: the configured URL itself is the DAV endpoint (path "/").
    Mock::given(method("PROPFIND"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(principal_207()))
        .mount(&server)
        .await;
    let results = discover(&base, USER, &secret(), true).await;
    let wk = step(&results, "well-known");
    assert_eq!(
        wk.status,
        StepStatus::Ok,
        "well-known 404 must use the escape hatch (Ok), got {:?}: {}",
        wk.status,
        wk.detail
    );
    assert!(
        wk.detail.to_lowercase().contains("escape hatch"),
        "detail should mention the escape hatch: {}",
        wk.detail
    );
    let principal = step(&results, "principal");
    assert_eq!(
        principal.status,
        StepStatus::Ok,
        "principal must use the base URL as the endpoint after a 404"
    );
}

#[tokio::test]
async fn cross_host_redirect_is_proxy_trap_not_followed() {
    let server = MockServer::start().await;
    let base = format!("http://127.0.0.1:{}/", server.address().port());
    // A well-known redirect to a DIFFERENT host is a proxy misconfiguration.
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(
            ResponseTemplate::new(301)
                .insert_header("location", "http://caldav.internal.example/remote.php/dav/"),
        )
        .mount(&server)
        .await;
    let results = discover(&base, USER, &secret(), true).await;
    let wk = step(&results, "well-known");
    assert_eq!(
        wk.status,
        StepStatus::ProxyTrap,
        "cross-host redirect must be a ProxyTrap, got {:?}: {}",
        wk.status,
        wk.detail
    );
    assert_eq!(
        results.len(),
        2,
        "chain must stop at the proxy trap (normalize + well-known), got {} steps",
        results.len()
    );
}

#[tokio::test]
async fn timeout_step_distinct_from_http_status() {
    let server = MockServer::start().await;
    let base = format!("http://127.0.0.1:{}/", server.address().port());
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
        .mount(&server)
        .await;
    // Short read deadline so the 5s-delayed response trips the transport timeout.
    let results = discover_with_timeouts(
        &base,
        USER,
        &secret(),
        true,
        Duration::from_secs(2),
        Duration::from_millis(200),
    )
    .await;
    let wk = step(&results, "well-known");
    assert_eq!(
        wk.status,
        StepStatus::Timeout,
        "a delayed response must map to the transport Timeout status, not an HTTP status; got {:?}: {}",
        wk.status,
        wk.detail
    );
}

#[tokio::test]
async fn blocked_loopback_url_without_allow_private() {
    // 127.0.0.1 is in the default-deny blocklist; without the per-connection
    // opt-in the request-time SSRF guard must fail closed (D-13) at step 0.
    let results = discover("http://127.0.0.1:8443/", USER, &secret(), false).await;
    assert_eq!(
        results.len(),
        1,
        "chain must stop at the blocked step, got {} steps",
        results.len()
    );
    assert_eq!(
        results[0].status,
        StepStatus::Blocked,
        "loopback without allow_private must be Blocked, got {:?}",
        results[0].status
    );
}

// --- CLI-level tests (run the real binary against in-process wiremock) -----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_401_prints_bridge_hint() {
    let server = MockServer::start().await;
    let port = server.address().port();
    Mock::given(method("GET"))
        .and(path("/.well-known/caldav"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    // google.localhost resolves to 127.0.0.1/::1; wiremock listens on
    // 127.0.0.1 and hyper-util falls back across the pinned addresses.
    let url = format!("http://google.localhost:{port}/");
    let config = write_config(&url, true);
    let output = run_caldav_test(&config);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_file(&config).ok();
    assert!(
        !output.status.success(),
        "a 401 must exit non-zero; output: {combined}"
    );
    assert!(
        combined.contains("OAuth2") || combined.contains("vdirsyncer"),
        "google 401 should print the OAuth2 bridge hint, got: {combined}"
    );
    assert!(
        !combined.contains(PASS),
        "CLI output must never contain the password"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_happy_chain_exits_zero_prints_steps() {
    let (_a, _b, base) = setup_happy_chain().await;
    let config = write_config(&base, true);
    let output = run_caldav_test(&config);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_file(&config).ok();
    assert!(
        output.status.success(),
        "happy chain should exit 0, got {:?}; output: {combined}",
        output.status
    );
    assert!(
        combined.contains("step"),
        "output should contain 'step', got: {combined}"
    );
    for name in [
        "normalize",
        "well-known",
        "principal",
        "calendar-home",
        "calendars",
        "report-set",
    ] {
        assert!(
            combined.contains(name),
            "output should contain step name '{name}', got: {combined}"
        );
    }
    assert!(
        !combined.contains(PASS),
        "CLI output must never contain the password"
    );
}
