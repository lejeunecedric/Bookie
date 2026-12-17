//! 05-02 (CAL-05, TM-P5-01w/TM-P5-04w): CalendarWriter seam acceptance
//! through wiremock — `If-None-Match: *` create, byte-for-byte conditional
//! PUT/DELETE, the D-31 outcome vocabulary, and credential-secrecy
//! invariants (sanitized failure classes, redacted Debug).
//!
//! Wiremock fixtures only — never real servers, never real credentials.
//! Loopback fixtures use `allow_private = true` (02-02 environment note:
//! wiremock binds 127.0.0.1, which the SSRF blocklist rejects otherwise).

use bookie::calendar::writer::{
    CalWriteCtx, CaldavWriter, CalendarWriter, NoopWriter, ReadOutcome, WriteOutcome,
};
use wiremock::matchers;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Minimal ICS body — the writer forwards it as-is; content is 05-04's job.
const ICS: &str = "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n";

/// The odd stored etag used across the suite — quotes, backslashes, spaces.
/// Must arrive on the wire byte-identical (TM-P5-04w).
const ODD_ETAG: &str = r#"W/"odd \"value\" with spaces""#;

/// Per-write context for the mock. The password literal is bound to a local
/// first (editor-scrubbing gotcha) and referenced from the struct literal.
fn write_ctx(base_url: &str) -> CalWriteCtx<'_> {
    let password: &[u8] = b"fixture-writer-secret";
    CalWriteCtx {
        username: "fixture-user",
        password_bytes: password,
        base_url,
        allow_private: true,
    }
}

/// Task 1 first slice (owns the plan RED): create must PUT
/// `{collection}/{uid}.ics` with `If-None-Match: *` and capture the response
/// ETag VERBATIM — `W/` prefix and quotes intact (TM-P5-04w).
#[tokio::test]
async fn create_sends_inm_star_and_captures_etag_verbatim() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-abc.ics"))
        .respond_with(ResponseTemplate::new(201).insert_header("ETag", "W/\"v1\""))
        .mount(&mock)
        .await;

    let base = format!("{}/dav/work", mock.uri());
    let outcome = CaldavWriter.create(write_ctx(&base), "uid-abc", ICS).await;

    assert_eq!(
        outcome,
        WriteOutcome::Written {
            etag: Some("W/\"v1\"".to_string())
        },
        "etag captured VERBATIM — W/ prefix and quotes byte-identical"
    );

    let reqs = mock.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0]
            .headers
            .get("If-None-Match")
            .and_then(|v| v.to_str().ok()),
        Some("*"),
        "create must send If-None-Match: *"
    );
    assert_eq!(
        reqs[0]
            .headers
            .get("Content-Type")
            .and_then(|v| v.to_str().ok()),
        Some("text/calendar; charset=utf-8"),
        "create must declare the text/calendar content type"
    );
    assert_eq!(
        String::from_utf8_lossy(&reqs[0].body),
        ICS,
        "the ICS body is forwarded as-is"
    );
}

/// PD-47: the collection-URL join is trailing-slash-aware — a base ending
/// in `/` must not produce a double slash (which would 404 on the fixture).
#[tokio::test]
async fn create_join_is_trailing_slash_aware() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-ts.ics"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&mock)
        .await;

    let base = format!("{}/dav/work/", mock.uri());
    let outcome = CaldavWriter.create(write_ctx(&base), "uid-ts", ICS).await;
    assert!(
        matches!(outcome, WriteOutcome::Written { .. }),
        "trailing-slash base must join to a single slash, got {outcome:?}"
    );
}

/// D-31: 412 AND 405 on create both mean "UID already exists" — the saga
/// switches to the update path.
#[tokio::test]
async fn create_conflict_maps_to_update_signal() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-412.ics"))
        .respond_with(ResponseTemplate::new(412))
        .mount(&mock)
        .await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-405.ics"))
        .respond_with(ResponseTemplate::new(405))
        .mount(&mock)
        .await;

    let base = format!("{}/dav/work", mock.uri());
    assert_eq!(
        CaldavWriter.create(write_ctx(&base), "uid-412", ICS).await,
        WriteOutcome::ConflictOnCreate,
        "412 on create is the update-path signal"
    );
    assert_eq!(
        CaldavWriter.create(write_ctx(&base), "uid-405", ICS).await,
        WriteOutcome::ConflictOnCreate,
        "405 on create is the update-path signal"
    );
}

/// TM-P5-04w both ways: the stored etag reaches the wire byte-identical
/// (exact-header matcher), and the new response etag is captured verbatim.
#[tokio::test]
async fn update_sends_stored_etag_byte_for_byte() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-xyz.ics"))
        .and(matchers::header("If-Match", ODD_ETAG))
        .respond_with(ResponseTemplate::new(204).insert_header("ETag", r#"W/"v2""#))
        .mount(&mock)
        .await;

    let href = format!("{}/dav/work/uid-xyz.ics", mock.uri());
    let outcome = CaldavWriter
        .update(write_ctx(""), &href, ODD_ETAG, ICS)
        .await;

    assert_eq!(
        outcome,
        WriteOutcome::Written {
            etag: Some(r#"W/"v2""#.to_string())
        },
        "new etag captured byte-identical"
    );
    let reqs = mock.received_requests().await.unwrap();
    assert_eq!(
        reqs[0]
            .headers
            .get("If-Match")
            .and_then(|v| v.to_str().ok()),
        Some(ODD_ETAG),
        "stored etag must arrive byte-for-byte — no trim, no quote-strip"
    );
}

/// D-31: 412 on update means the stored pointer is stale — caller re-reads.
#[tokio::test]
async fn update_412_maps_to_precondition_failed() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-412.ics"))
        .respond_with(ResponseTemplate::new(412))
        .mount(&mock)
        .await;

    let href = format!("{}/dav/work/uid-412.ics", mock.uri());
    assert_eq!(
        CaldavWriter
            .update(write_ctx(""), &href, ODD_ETAG, ICS)
            .await,
        WriteOutcome::PreconditionFailed
    );
}

/// TM-P5-04w capture leg on GET: the probe's etag is verbatim.
#[tokio::test]
async fn read_etag_found_captures_verbatim() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/dav/work/uid-read.ics"))
        .respond_with(ResponseTemplate::new(200).insert_header("ETag", ODD_ETAG))
        .mount(&mock)
        .await;

    let href = format!("{}/dav/work/uid-read.ics", mock.uri());
    assert_eq!(
        CaldavWriter.read_etag(write_ctx(""), &href).await,
        ReadOutcome::Found {
            etag: ODD_ETAG.to_string()
        },
        "GET-captured etag must be byte-identical"
    );
}

/// D-31: 404 on the probe maps to NotFound.
#[tokio::test]
async fn read_etag_404_maps_to_not_found() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/dav/work/gone.ics"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&mock)
        .await;

    let href = format!("{}/dav/work/gone.ics", mock.uri());
    assert_eq!(
        CaldavWriter.read_etag(write_ctx(""), &href).await,
        ReadOutcome::NotFound
    );
}

/// Conditional delete: stored etag ⇒ `If-Match` sent verbatim; 2xx resolves
/// `Written { etag: None }` (D-31).
#[tokio::test]
async fn delete_with_etag_sends_if_match() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("DELETE"))
        .and(matchers::path("/dav/work/uid-del.ics"))
        .and(matchers::header("If-Match", ODD_ETAG))
        .respond_with(ResponseTemplate::new(204))
        .mount(&mock)
        .await;

    let href = format!("{}/dav/work/uid-del.ics", mock.uri());
    let outcome = CaldavWriter
        .delete(write_ctx(""), &href, Some(ODD_ETAG))
        .await;
    assert_eq!(
        outcome,
        WriteOutcome::Written { etag: None },
        "delete resolves Written with no etag"
    );
    let reqs = mock.received_requests().await.unwrap();
    assert_eq!(
        reqs[0]
            .headers
            .get("If-Match")
            .and_then(|v| v.to_str().ok()),
        Some(ODD_ETAG),
        "conditional delete sends the stored etag byte-for-byte"
    );
}

/// Plain delete: no stored etag ⇒ NO `If-Match` header on the wire.
#[tokio::test]
async fn delete_without_etag_sends_plain() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("DELETE"))
        .and(matchers::path("/dav/work/uid-plain.ics"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&mock)
        .await;

    let href = format!("{}/dav/work/uid-plain.ics", mock.uri());
    assert_eq!(
        CaldavWriter.delete(write_ctx(""), &href, None).await,
        WriteOutcome::Written { etag: None }
    );
    let reqs = mock.received_requests().await.unwrap();
    assert!(
        reqs[0].headers.get("If-Match").is_none(),
        "plain delete must NOT carry If-Match"
    );
}

/// D-31: 404 on delete ⇒ NotFound — the saga's idempotent-success signal.
#[tokio::test]
async fn delete_404_is_not_found() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("DELETE"))
        .and(matchers::path("/dav/work/uid-gone.ics"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&mock)
        .await;

    let href = format!("{}/dav/work/uid-gone.ics", mock.uri());
    assert_eq!(
        CaldavWriter
            .delete(write_ctx(""), &href, Some(ODD_ETAG))
            .await,
        WriteOutcome::NotFound,
        "404-on-delete is the saga's idempotent-success signal"
    );
}

/// PD-42 discipline extends to writer errors: a 500 whose body carries a
/// fake secret must yield a sanitized static class — never the body, never
/// any credential material.
#[tokio::test]
async fn failed_class_is_sanitized() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-500.ics"))
        .respond_with(
            ResponseTemplate::new(500)
                .set_body_string("internal error: db password=fixture-writer-secret"),
        )
        .mount(&mock)
        .await;

    let base = format!("{}/dav/work", mock.uri());
    match CaldavWriter.create(write_ctx(&base), "uid-500", ICS).await {
        WriteOutcome::Failed(class) => {
            assert!(
                !class.contains("fixture-writer-secret"),
                "failure class leaked the server body credential: {class}"
            );
            assert!(
                !class.contains("internal error") && !class.contains("db password"),
                "failure class leaked the server body: {class}"
            );
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

/// TM-P5-01w: a 401's outcome string carries no substring of the test
/// password and no "Basic " auth material.
#[tokio::test]
async fn writer_errors_never_carry_credentials() {
    let mock = MockServer::start().await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path("/dav/work/uid-401.ics"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&mock)
        .await;

    let base = format!("{}/dav/work", mock.uri());
    let outcome = CaldavWriter.create(write_ctx(&base), "uid-401", ICS).await;
    let shown = format!("{outcome:?}");
    assert!(
        !shown.contains("fixture-writer-secret")
            && !shown.contains("fixture")
            && !shown.contains("Basic "),
        "error path leaked credential material: {shown}"
    );
}

/// TM-P5-01w: CalWriteCtx's manual Debug redacts password_bytes — the
/// formatted output contains no credential fragment.
#[test]
fn write_ctx_debug_redacts_password() {
    let ctx = write_ctx("http://127.0.0.1:1");
    let shown = format!("{ctx:?}");
    assert!(
        !shown.contains("fixture-writer-secret"),
        "Debug leaked the password: {shown}"
    );
    assert!(
        shown.contains("[redacted]"),
        "Debug should mark the password field redacted: {shown}"
    );
}

/// D-28 fail-safe substrate: NoopWriter is inert for all four methods —
/// every one resolves to the permanent-skip class, so a calendar-less
/// saga can never panic.
#[tokio::test]
async fn noop_writer_is_inert() {
    let w = NoopWriter;
    let ctx = write_ctx("http://127.0.0.1:1");
    let href = "http://127.0.0.1:1/dav/work/uid.ics";

    assert_eq!(
        w.create(ctx, "uid", ICS).await,
        WriteOutcome::Failed("write-back disabled".to_string())
    );
    assert_eq!(
        w.update(write_ctx(""), href, ODD_ETAG, ICS).await,
        WriteOutcome::Failed("write-back disabled".to_string())
    );
    assert_eq!(
        w.delete(write_ctx(""), href, Some(ODD_ETAG)).await,
        WriteOutcome::Failed("write-back disabled".to_string())
    );
    assert_eq!(
        w.read_etag(write_ctx(""), href).await,
        ReadOutcome::Failed("write-back disabled".to_string())
    );
}
