//! Header language selector: native vertical menu in the public booking header.
mod common;
use axum::http::StatusCode;
use common::*;

#[tokio::test]
async fn selector_is_in_the_header_for_both_logo_positions_and_without_logo() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    for (position, with_logo) in [("left", true), ("right", true), ("left", false)] {
        let logo = with_logo.then_some(include_bytes!("fixtures/branding/logo.jpg").as_slice());
        sqlx::query(
            "UPDATE branding SET logo_position=?, logo_blob=?, logo_content_type=? WHERE id=1",
        )
        .bind(position)
        .bind(logo)
        .bind(with_logo.then_some("image/jpeg"))
        .execute(store.pool())
        .await
        .unwrap();
        let (status, body) = get(&app, "/h/host/30min").await;
        assert_eq!(status, StatusCode::OK);
        let header = body
            .split("<header class=\"brand-banner")
            .nth(1)
            .expect("booking header");
        let header = header.split("</header>").next().unwrap();
        assert!(header.contains(&format!("brand-{position}")), "position");
        assert!(header.contains("<details"), "native dropdown in header");
        assert!(header.contains("<summary"), "keyboard-operable summary");
        assert!(
            header.contains("aria-label=\"Choose language\""),
            "accessible menu name"
        );
        for lang in ["fr", "en", "de", "es"] {
            assert!(
                header.contains(&format!("data-bookie-lang=\"{lang}\"")),
                "missing {lang}"
            );
        }
        assert_eq!(header.contains("class=\"brand-logo\""), with_logo);
        assert_eq!(
            body.matches("class=\"lang-switch\"").count(),
            1,
            "one selector per page"
        );
    }
}

#[tokio::test]
async fn selector_keeps_day_and_timezone_without_javascript() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);
    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07&tz=America%2FNew_York").await;
    assert_eq!(status, StatusCode::OK);
    let before = body.split("data-bookie-lang=\"fr\"").next().unwrap();
    let href = before
        .rsplit("href=\"")
        .next()
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let href = href.replace("&amp;", "&").replace("&#38;", "&");
    assert!(href.contains("day=2026-12-07"));
    assert!(href.contains("tz=America%2FNew_York"));
    assert!(href.contains("lang=fr"));
    let (status, page) = get(&app, &format!("/h/host/30min{href}")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("<html lang=\"fr\""));
}

#[tokio::test]
async fn selector_preserves_reschedule_token_without_javascript() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let form = "name=Alice&email=alice%40example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, body) = get(&app, &location.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    let before = body.split("/reschedule?t=").next().unwrap();
    let prefix = before.rsplit("href=\"").next().unwrap();
    let after = body
        .split("/reschedule?t=")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let url = format!("{prefix}/reschedule?t={after}")
        .replace("&amp;", "&")
        .replace("&#38;", "&");
    let (status, picker) = get(&app, &url).await;
    assert_eq!(status, StatusCode::OK);
    let before = picker.split("data-bookie-lang=\"fr\"").next().unwrap();
    let href = before
        .rsplit("href=\"")
        .next()
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let href = href.replace("&amp;", "&").replace("&#38;", "&");
    assert!(href.contains("t="), "token must survive a language change");
    let path = url.split('?').next().unwrap();
    let (status, _) = get(&app, &format!("{path}{href}")).await;
    assert_eq!(status, StatusCode::OK);
    let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM bookings WHERE status='confirmed'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1, "language switch must not cancel the booking");
}

#[tokio::test]
async fn selector_preserves_confirmation_secret_without_javascript() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);
    let form = "name=Alice&email=alice%40example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.unwrap();
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);
    let before = body.split("data-bookie-lang=\"fr\"").next().unwrap();
    let href = before
        .rsplit("href=\"")
        .next()
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let href = href.replace("&amp;", "&").replace("&#38;", "&");
    assert!(
        href.contains("s="),
        "confirmation secret must survive a language change"
    );
    let path = location.split('?').next().unwrap();
    let (status, _) = get(&app, &format!("{path}{href}")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "language switch keeps confirmation accessible"
    );
}
