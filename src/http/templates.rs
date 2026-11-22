//! askama 0.16 → axum bridge. askama 0.16 has NO axum/IntoResponse feature
//! (verified against the published crates.io feature list 2026-11-20), so we
//! ship the thin `HtmlTemplate` newtype the skeleton locked.

use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

/// Render an askama template as `text/html`; a render failure is a 500 with
/// the UI-SPEC generic error copy (never a blank page, never a panic).
pub struct HtmlTemplate<T: Template>(pub T);

impl<T: Template> IntoResponse for HtmlTemplate<T> {
    fn into_response(self) -> Response {
        match self.0.render() {
            Ok(html) => Html(html).into_response(),
            Err(e) => {
                tracing::error!(error = %e, "template render failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    crate::http::public::SERVER_ERROR_COPY,
                )
                    .into_response()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// D-06 accent tokens: server-emitted inline :root block
// ---------------------------------------------------------------------------

/// Parse `#rrggbb` / `#rgb` into (r, g, b); `None` on anything else.
fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim().trim_start_matches('#');
    let expand = |c: &str| u8::from_str_radix(c, 16);
    match s.len() {
        3 => {
            let chars: Vec<char> = s.chars().collect();
            // #rgb expands by duplicating each nibble: #f00 -> #ff0000.
            let dup = |c: char| u8::from_str_radix(&format!("{c}{c}"), 16);
            Some((
                dup(chars[0]).ok()?,
                dup(chars[1]).ok()?,
                dup(chars[2]).ok()?,
            ))
        }
        6 => Some((
            expand(&s[0..2]).ok()?,
            expand(&s[2..4]).ok()?,
            expand(&s[4..6]).ok()?,
        )),
        _ => None,
    }
}

/// WCAG relative luminance (ITU-R BT.709 linearization).
fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
    let lin = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// WCAG contrast ratio between two colors.
fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Pick the readable text color for an accent background: the HIGHER
/// contrast ratio against white vs black wins (UI-SPEC: not a fixed
/// luminance threshold). Dark-mode black is the token table's `#0b0d10`.
fn contrast_winner(rgb: (u8, u8, u8), dark: bool) -> String {
    let white = contrast(rgb, (255, 255, 255));
    let black = contrast(rgb, (0, 0, 0));
    if white >= black {
        "#ffffff".to_string()
    } else if dark {
        "#0b0d10".to_string() // token table dark ink
    } else {
        "#000000".to_string()
    }
}

/// Fixed color-mix fallback rule (UI-SPEC D-06): dark accent = accent
/// lightened toward white 30% (precomputed in Rust — no JS, no color-mix).
fn lighten_toward_white((r, g, b): (u8, u8, u8)) -> (u8, u8, u8) {
    let mix = |c: u8| (0.7 * f64::from(c) + 0.3 * 255.0).round().clamp(0.0, 255.0) as u8;
    (mix(r), mix(g), mix(b))
}

/// Build the inline `:root` accent block emitted in base.html (D-06):
/// `--accent`, `--accent-contrast` (contrast-winner), `--accent-soft`
/// (12% alpha), plus the Rust-computed dark variant. Unparseable accent
/// colors fall back to the UI-SPEC default `#2563eb` (config resolve is
/// the validation boundary; this is defense in depth).
pub fn accent_css(accent_color: &str) -> String {
    let light = parse_hex(accent_color).unwrap_or((0x25, 0x63, 0xeb));
    let dark = lighten_toward_white(light);
    let rgba = |(r, g, b): (u8, u8, u8)| format!("rgba({r}, {g}, {b}, 0.12)");
    let hex = |(r, g, b): (u8, u8, u8)| format!("#{r:02x}{g:02x}{b:02x}");
    let mut out = String::from(":root{");
    out.push_str(&format!(
        "--accent:{};--accent-contrast:{};--accent-soft:{};",
        hex(light),
        contrast_winner(light, false),
        rgba(light)
    ));
    out.push_str("}@media (prefers-color-scheme:dark){:root{");
    out.push_str(&format!(
        "--accent:{};--accent-contrast:{};--accent-soft:{};",
        hex(dark),
        contrast_winner(dark, true),
        rgba(dark)
    ));
    out.push_str("}}");
    out
}

#[cfg(test)]
mod accent_tests {
    use super::*;

    #[test]
    fn default_accent_gets_white_contrast() {
        // #2563eb: contrast vs white ≈ 5.2, vs black ≈ 4.0 → white wins.
        let css = accent_css("#2563eb");
        assert!(css.contains("--accent:#2563eb"));
        assert!(css.contains("--accent-contrast:#ffffff"));
        assert!(css.contains("--accent-soft:rgba(37, 99, 235, 0.12)"));
        assert!(css.contains("prefers-color-scheme:dark"));
        // dark variant is the lightened mix, dark ink contrast
        assert!(css.contains("--accent-soft:rgba(102, 146, 241, 0.12)"));
        assert!(css.contains("--accent-contrast:#0b0d10"));
    }

    #[test]
    fn light_accent_picks_black_text() {
        // A pale yellow accent: white text would be unreadable.
        let css = accent_css("#fff2a8");
        let light_block = css.split('@').next().unwrap();
        assert!(
            light_block.contains("--accent-contrast:#000000"),
            "pale accent must get black text: {css}"
        );
    }

    #[test]
    fn contrast_winner_beats_luminance_threshold() {
        // Mid gray #7f7f7f: vs white 4.6 vs black 4.6 — tie keeps white
        // deterministically; the point is the ratio comparison runs, not a
        // threshold. #7d7d7d tips to black.
        assert_eq!(contrast_winner((0x7d, 0x7D, 0x7D), false), "#000000");
        assert_eq!(contrast_winner((0x25, 0x63, 0xEB), false), "#ffffff");
    }

    #[test]
    fn invalid_accent_falls_back_to_default() {
        let css = accent_css("not-a-color");
        assert!(css.contains("--accent:#2563eb"));
    }

    #[test]
    fn short_hex_expands() {
        let css = accent_css("#f00");
        assert!(css.contains("--accent:#ff0000"));
    }
}
