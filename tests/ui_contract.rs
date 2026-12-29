//! UI-SPEC contract suite (plan 01-03): embedded assets, CSS token system,
//! day strip + htmx affordances, tz selector, form partials.
//! Written TDD-first against the UI-SPEC (01-UI-SPEC.md) — the assertions
//! encode the Page 1 contract, Copy table and accessibility rules verbatim.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::*;
use tower::ServiceExt;

fn manifest_dir() -> &'static str {
    env!("CARGO_MANIFEST_DIR")
}

/// POST a form with extra headers (HX-Request simulation).
async fn post_form_hx(app: &axum::Router, uri: &str, form: &str, hx: bool) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/x-www-form-urlencoded");
    if hx {
        builder = builder.header("hx-request", "true");
    }
    let resp = app
        .clone()
        .oneshot(builder.body(Body::from(form.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

// ---------------------------------------------------------------------------
// Embedded assets (TM-P1-04: two fixed routes only)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn assets_served_at_fixed_routes_only() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, _) = get(&app, "/static/css/app.css").await;
    assert_eq!(status, StatusCode::OK, "app.css served");
    let (status, _) = get(&app, "/static/css/admin.css").await;
    assert_eq!(status, StatusCode::OK, "admin.css served");
    let (status, _) = get(&app, "/static/js/htmx.min.js").await;
    assert_eq!(status, StatusCode::OK, "htmx vendored");

    // No path-parameter route: anything else under /static is the 404 fallback.
    let (status, _) = get(&app, "/static/css/evil.css").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get(&app, "/static/js/../../etc/passwd").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// CSS micro-architecture (D-06 / UI-SPEC token table)
// ---------------------------------------------------------------------------

#[test]
fn css_token_system_under_12kb() {
    let css = std::fs::read_to_string(format!("{}/static/css/app.css", manifest_dir()))
        .expect("app.css exists");
    assert!(
        css.len() < 12288,
        "app.css must be < 12 KB uncompressed, got {} bytes",
        css.len()
    );
    // Token table essentials (light base values).
    for token in [
        "--bg: #fafafa",
        "--surface: #ffffff",
        "--text: #16181d",
        "--text-muted: #5b6169",
        "--danger: #dc2626",
        "--sp-xs: 4px",
        "--sp-3xl: 64px",
        "--fs-display: 28px",
        "--focus-ring",
        "--sh-pop",
    ] {
        assert!(css.contains(token), "app.css missing token {token:?}");
    }
    // Dark mode via prefers-color-scheme (D-06).
    assert!(
        css.contains("prefers-color-scheme: dark"),
        "dark override block required"
    );
    assert!(css.contains("#101216"), "dark --bg token");
    // System font stack (D-06).
    assert!(
        css.contains("-apple-system") && css.contains("BlinkMacSystemFont"),
        "system font stack required"
    );
    // Component classes from the micro-architecture contract.
    for cls in [
        ".container",
        ".card",
        ".day-strip",
        ".slot",
        ".field",
        ".btn",
        ".is-loading",
    ] {
        assert!(css.contains(cls), "app.css missing class {cls:?}");
    }
    // Slot grid geometry per UI-SPEC: auto-fill minmax(104px,1fr).
    assert!(
        css.contains("minmax(104px, 1fr)") || css.contains("minmax(104px,1fr)"),
        "slot grid minmax(104px,1fr)"
    );
}

// ---------------------------------------------------------------------------
// Page 1 — day strip, slots panel, accessibility contract
// ---------------------------------------------------------------------------

#[tokio::test]
async fn slot_page_day_strip_contract() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);

    // 14 day chips (fixed clock Mon 2026-12-07 → 14 days).
    let chips = body.matches("class=\"day ").count() + body.matches("class=\"day\"").count();
    assert_eq!(chips, 14, "exactly 14 day chips; body:\n{body}");

    // Zero-slot days (Sat 12 / Sun 13 Dec) are aria-disabled + not focusable.
    assert!(
        body.contains("aria-disabled=\"true\"") && body.contains("tabindex=\"-1\""),
        "zero-slot chips must be aria-disabled + tabindex=-1"
    );

    // Day chips are real anchors with the htmx enhancement (D-03).
    assert!(body.contains("href=\"?day="), "no-JS fallback hrefs");
    assert!(
        body.contains("hx-get=\"/h/host/30min/slots?day="),
        "htmx day switching"
    );
    assert!(
        body.contains("hx-target=\"#slots-panel\""),
        "day chips target #slots-panel"
    );
    assert!(
        body.contains("hx-push-url=\"?day="),
        "day switches push history"
    );

    // Accessibility contract: strip label + selected chip aria-pressed.
    assert!(
        body.contains("aria-label=\"Choose a day\""),
        "day strip aria-label"
    );
    assert!(
        body.contains("aria-pressed=\"true\""),
        "selected chip aria-pressed"
    );

    // htmx panel: aria-live polite.
    assert!(
        body.contains("id=\"slots-panel\"") && body.contains("aria-live=\"polite\""),
        "#slots-panel aria-live"
    );

    // Group headings + role=group aria-labelledby (UI-SPEC accessibility).
    assert!(body.contains("Morning"), "group heading Morning");
    assert!(
        body.contains("role=\"group\"") && body.contains("aria-labelledby="),
        "slot groups labelled by heading"
    );

    // Slot buttons carry the host wall-clock value in the form URL
    // (submit contract unchanged) and render HH:MM.
    assert!(
        body.contains("slot=2026-12-07T09:00:00"),
        "slot value in hx-get form URL"
    );
}

// ---------------------------------------------------------------------------
// Page 1 — tz line, Intl auto-detect, native select popover (D-04)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn slot_page_tz_selector_contract() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);

    // Copy table: "Showing times in {zone} — change"
    assert!(
        body.contains("Showing times in Europe/Paris — "),
        "tz line copy"
    );
    assert!(body.contains("class=\"tz-change\""), "change link");

    // Native select popover with ~40 curated zones (+ detected/current).
    assert!(body.contains("<select"), "native select required");
    let options = body.matches("<option").count();
    assert!(
        options >= 40,
        "~40 curated IANA zones expected, got {options}"
    );
    assert!(
        body.contains("Europe/Paris"),
        "current zone present in options"
    );

    // Inline Intl auto-detect (few lines, no build step) + cookie write.
    assert!(
        body.contains("Intl.DateTimeFormat().resolvedOptions().timeZone"),
        "Intl auto-detect snippet"
    );
    assert!(
        body.contains("bookie_tz="),
        "snippet writes the bookie_tz cookie"
    );
}

// ---------------------------------------------------------------------------
// base.html — embedded stylesheet, vendored htmx, inline accent block, footer
// ---------------------------------------------------------------------------

#[tokio::test]
async fn base_page_contract() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);

    assert!(
        body.contains("href=\"/static/css/app.css\""),
        "link to embedded stylesheet"
    );
    assert!(
        body.contains("src=\"/static/js/htmx.min.js\""),
        "vendored htmx script tag"
    );
    // D-06: server-emitted inline :root accent block with derived tokens.
    assert!(
        body.contains("--accent:") && body.contains("--accent-contrast:"),
        "inline accent :root block"
    );
    assert!(
        body.contains("--accent-soft:"),
        "accent-soft 12% alpha token"
    );
    // Copy table footer.
    assert!(
        body.contains("<footer><a href=\"https://github.com/lejeunecedric/Bookie\">Booked with Bookie</a></footer>"),
        "footer copy"
    );
    // Copy table header/meta.
    assert!(
        body.contains("Book time with Test Host"),
        "page header copy"
    );
    assert!(
        body.contains("30 min · with Test Host"),
        "event meta line copy"
    );
    // Title pattern "{Event title} · {Host name}".
    assert!(
        body.contains("<title>30 Minute Meeting · Test Host</title>"),
        "title pattern"
    );
}

// ---------------------------------------------------------------------------
// htmx fragments — slots panel + booking form partials
// ---------------------------------------------------------------------------

#[tokio::test]
async fn slots_fragment_returns_for_day_and_tz() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    // ?day= switch (Tue 8 Dec).
    let (status, body) = get(&app, "/h/host/30min/slots?day=2026-12-08").await;
    assert_eq!(status, StatusCode::OK, "slots fragment for ?day=");
    assert!(body.contains("Morning"), "fragment carries group headings");
    assert!(!body.contains("<html"), "fragment only — no full page");

    // ?tz= switch: 09:00 Paris renders as 13:30 Kolkata.
    let (status, body) = get(&app, "/h/host/30min/slots?tz=Asia%2FKolkata").await;
    assert_eq!(status, StatusCode::OK, "slots fragment for ?tz=");
    assert!(
        body.contains(">13:30<"),
        "visitor-zone slot labels in fragment"
    );
}

// ---------------------------------------------------------------------------
// REGRESSION (OOB swaps on day switch): the /slots fragment must carry, beside
// the slots panel, an out-of-band day strip re-render (new is-selected chip)
// and an out-of-band #booking-panel cleared of any booking form. Before the
// fix the fragment had no OOB payloads, so the strip kept the stale selection
// and a previously opened booking form survived a day change.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn slots_fragment_oob_updates_day_strip_and_clears_booking_panel() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min/slots?day=2026-12-08").await;
    assert_eq!(status, StatusCode::OK, "slots fragment for ?day=");

    // OOB day strip: a <nav> whose opening tag carries both hx-swap-oob and
    // class="day-strip" (attribute order irrelevant).
    let mut oob_nav_inner: Option<&str> = None;
    for seg in body.split("<nav").skip(1) {
        let open_end = seg.find('>').expect("nav opening tag closes");
        let open_tag = &seg[..open_end];
        if open_tag.contains("hx-swap-oob") && open_tag.contains("class=\"day-strip\"") {
            let inner = &seg[open_end + 1..];
            let close = inner.find("</nav>").expect("OOB day-strip nav closes");
            oob_nav_inner = Some(&inner[..close]);
            break;
        }
    }
    let nav_inner = oob_nav_inner.unwrap_or_else(|| {
        panic!("fragment must carry an OOB <nav hx-swap-oob class=\"day-strip\">; body:\n{body}")
    });

    // The OOB strip marks is-selected on the anchor whose href targets the
    // requested day.
    let selected = nav_inner
        .split('<')
        .skip(1)
        .filter(|seg| seg.starts_with("a ") || seg.starts_with("a\n") || seg.starts_with("a\t"))
        .filter_map(|seg| {
            let tag = seg.split('>').next()?;
            let href = tag.split("href=\"").nth(1)?.split('"').next()?;
            Some((tag, href))
        })
        .find(|(tag, href)| href.contains("day=2026-12-08") && tag.contains("is-selected"));
    assert!(
        selected.is_some(),
        "OOB day strip must mark is-selected on the day=2026-12-08 anchor; nav:\n{nav_inner}"
    );

    // OOB booking panel: an element with id="booking-panel" + hx-swap-oob,
    // cleared of any booking form. Search on the id attribute (NOT on '<'
    // segments — a split('<') truncates each segment at the next tag start,
    // which hides the closing </div> of an empty OOB element).
    let mut panel_inner: Option<&str> = None;
    let mut search: &str = body.as_str();
    while let Some(pos) = search.find("id=\"booking-panel\"") {
        let seg = &search[pos..];
        let open_end = seg.find('>').expect("booking-panel opening tag closes");
        let open_tag = &seg[..open_end];
        if open_tag.contains("hx-swap-oob") {
            let after = &seg[open_end + 1..];
            let close_idx = after.find("</div>").expect("OOB #booking-panel closes");
            panel_inner = Some(&after[..close_idx]);
            break;
        }
        search = &search[pos + 1..];
    }
    let panel = panel_inner.unwrap_or_else(|| {
        panic!("fragment must carry an OOB element id=\"booking-panel\" hx-swap-oob; body:\n{body}")
    });
    assert!(
        !panel.contains("<form"),
        "OOB #booking-panel must be cleared of any booking form; inner:\n{panel}"
    );
}

// ---------------------------------------------------------------------------
// REGRESSION (fix-bookie-date): day-chip and tz-switch htmx requests must hit
// the /slots FRAGMENT endpoint, never the full-page route. Before the fix the
// chips carried hx-get="{{ d.href }}" — a query-only relative URL that
// resolves against the page URL /h/{host}/{event} (the slot_page route, which
// returns the complete HTML document), so htmx swapped an entire page into
// #slots-panel. The tz switch had the same defect via htmx.ajax("GET",
// "?tz=…") and additionally wrote its cookie under a placeholder name
// instead of TZ_COOKIE ("bookie_tz"), so the choice never persisted.
// These tests extract the URLs from the rendered page and fetch them
// exactly like htmx would (HX-Request: true).
// ---------------------------------------------------------------------------

/// Resolve a browser-relative reference against the page path (RFC 3986:
/// query-only and absolute-path references — the only shapes emitted).
fn resolve_against(page_path: &str, reference: &str) -> String {
    match reference.strip_prefix('?') {
        Some(q) => format!("{page_path}?{q}"),
        None => reference.to_string(),
    }
}

/// Extract the first `hx-get="…"` value inside the day-strip nav, unescaping
/// the HTML attribute encoding (&amp; → &) the way a browser's
/// getAttribute would.
fn day_strip_hx_get(body: &str) -> String {
    // The strip is <nav id="day-strip" class="day-strip" …> (the id was added
    // for the fragment's OOB swap; REQ-B2).
    let nav = body
        .split("id=\"day-strip\"")
        .nth(1)
        .expect("day strip nav present");
    let nav = nav.split("</nav>").next().expect("day strip closes");
    let rest = nav.split("hx-get=\"").nth(1).expect("day chip hx-get");
    rest.split('"')
        .next()
        .expect("hx-get closing quote")
        .replace("&amp;", "&")
}

#[tokio::test]
async fn day_chip_hx_get_returns_slots_fragment_not_full_page() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);

    // The URL htmx will issue on a day-chip click, resolved like a browser.
    let hx_get = day_strip_hx_get(&body);
    let uri = resolve_against("/h/host/30min", &hx_get);

    let (status, _hdrs, frag) = get_with_headers(&app, &uri, &[("hx-request", "true")]).await;
    assert_eq!(status, StatusCode::OK, "day-switch request succeeds");

    // The response must be the slots fragment ONLY. Any full-page marker
    // means a complete document was swapped into #slots-panel (the bug).
    for marker in [
        "<!DOCTYPE",
        "<html",
        "<title>",
        "id=\"tz-line\"",
        // "class=\"day-strip\"" is no longer forbidden here: the fragment now
        // legitimately carries an OOB day-strip <nav> (hx-swap-oob) so the
        // strip re-renders with the newly selected chip.
        "bookieApplyTz",
    ] {
        assert!(
            !frag.contains(marker),
            "day-switch response must be a fragment, found full-page marker {marker:?} \
             (chip hx-get={hx_get:?} resolved to {uri:?})"
        );
    }
    assert!(
        frag.contains("class=\"slot\"") || frag.contains("class=\"notice\""),
        "fragment carries slots or a state banner; body:\n{frag}"
    );
}

#[tokio::test]
async fn tz_switch_targets_slots_fragment_and_persists_bookie_tz_cookie() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);

    // The tz switch must re-request the /slots fragment via an absolute
    // path — a query-only "?tz=…" URL resolves to the full-page route and
    // htmx would swap the whole document into #slots-panel.
    assert!(
        body.contains("var SLOTS_FRAG = \"/h/host/30min/slots\";"),
        "tz switch fetches the /slots fragment endpoint"
    );
    // The cookie write must use the name the server reads (TZ_COOKIE =
    // "bookie_tz"); any other name means the choice never persists and the
    // Intl auto-detect re-fires on every load.
    assert!(
        body.contains("document.cookie = \"bookie_tz="),
        "tz switch writes the bookie_tz cookie"
    );
}

#[tokio::test]
async fn form_fragment_renders_with_selection_echo() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min/form?slot=2026-12-07T09%3A00%3A00").await;
    assert_eq!(status, StatusCode::OK, "form fragment");

    // Copy table: selection echo "Booked: {Tue 24 Nov, 14:00–14:30} ({zone})".
    assert!(
        body.contains("Booked: Mon 7 Dec, 09:00–09:30 (Europe/Paris)"),
        "selection echo copy; body:\n{body}"
    );
    // Copy table: form heading + fields + helper + CTA.
    assert!(body.contains("Your details"), "form heading");
    assert!(body.contains("Notes (optional)"), "notes label");
    assert!(
        body.contains("Additional attendees (optional)"),
        "attendees label"
    );
    assert!(
        body.contains("Comma-separated email addresses"),
        "attendees helper copy"
    );
    assert!(body.contains("Confirm booking"), "primary CTA");
    // Hidden field carries the slot (host wall-clock submit contract).
    assert!(
        body.contains("name=\"slot\" value=\"2026-12-07T09:00:00\""),
        "hidden slot field"
    );
    // Real label-for wiring (accessibility contract).
    assert!(
        body.contains("<label for=\"bk-name\"") && body.contains("<label for=\"bk-email\""),
        "label-for on inputs"
    );
    // Submitting state via htmx events, NOT hx-disable on the form.
    assert!(
        body.contains("hx-on::before:request") && body.contains("Booking…"),
        "submitting state via hx-on before/after-request"
    );
    assert!(
        !body.contains("hx-disable"),
        "hx-disable must not appear (UI-SPEC flag)"
    );
}

#[tokio::test]
async fn hx_invalid_submit_returns_form_partial_with_errors() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = post_form_hx(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T09%3A00%3A00&name=&email=not-an-email&notes=",
        true,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "422 partial");
    assert!(
        body.contains("Please tell us your name."),
        "name error copy; body:\n{body}"
    );
    assert!(
        // askama escapes the apostrophe in the Copy-table string.
        body.contains("That doesn&#39;t look like an email address."),
        "email error copy; body:\n{body}"
    );
    assert!(
        body.contains("aria-describedby="),
        "errors linked via aria-describedby"
    );
    assert!(
        !body.contains("<html"),
        "HX submit returns the form partial, not a full page"
    );
}

// ---------------------------------------------------------------------------
// No-JS fallback (D-03): plain form POST completes a booking
// ---------------------------------------------------------------------------

#[tokio::test]
async fn no_js_plain_form_post_completes_booking() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Plain form body (no HX headers) — the SSR fallback path.
    let (status, _, location) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T10%3A00%3A00&name=Plain+JS&email=plain%40example.com&notes=hi",
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "no-JS POST books (PRG)");
    assert!(location.is_some());

    // Day links are real anchors (full-page fallback) — asserted on the page.
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("href=\"?day="), "day links work without JS");
}

// ---------------------------------------------------------------------------
// Negative greps as tests (TM-P1-03 auto-escaping mandate)
// ---------------------------------------------------------------------------

#[test]
fn templates_never_use_safe_filters() {
    let dir = format!("{}/templates", manifest_dir());
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).expect("templates dir") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "html") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("|safe"),
            "askama auto-escaping must never be bypassed: {}",
            path.display()
        );
        checked += 1;
    }
    assert!(
        checked >= 6,
        "expected the full template set, got {checked}"
    );
}
