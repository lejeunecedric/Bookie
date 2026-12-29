//! Internationalization: supported locales and cookie-based selection.
//!
//! The visitor's locale is carried by the `bookie_lang` cookie. Parsing is
//! strict — only the exact lowercase codes `fr`, `en`, `de`, `es` are
//! accepted — and an absent or invalid cookie falls back to English
//! ([`Locale::En`]). This module deliberately has no HTTP dependency: the
//! `http/` layer passes it the raw `Cookie` header value.

pub mod admin_copy;
pub mod copy;

pub use admin_copy::AdminCopy;
pub use copy::PublicCopy;

/// Name of the cookie that carries the visitor's locale choice.
pub const LOCALE_COOKIE: &str = "bookie_lang";

/// A locale supported by Bookie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Locale {
    Fr,
    En,
    De,
    Es,
}

impl Locale {
    /// Every supported locale, in declaration order.
    pub const ALL: [Locale; 4] = [Locale::Fr, Locale::En, Locale::De, Locale::Es];

    /// Strict parsing: only the exact lowercase codes are accepted — no case
    /// folding, no trimming, no region subtags (`fr-FR` is rejected).
    pub fn parse(s: &str) -> Option<Locale> {
        match s {
            "fr" => Some(Locale::Fr),
            "en" => Some(Locale::En),
            "de" => Some(Locale::De),
            "es" => Some(Locale::Es),
            _ => None,
        }
    }

    /// The stable lowercase code (`fr`, `en`, `de`, `es`), used as the cookie
    /// value and in URLs.
    pub fn code(self) -> &'static str {
        match self {
            Locale::Fr => "fr",
            Locale::En => "en",
            Locale::De => "de",
            Locale::Es => "es",
        }
    }

    /// The locale's name in its own language, for display in the language
    /// selector.
    pub fn native_name(self) -> &'static str {
        match self {
            Locale::Fr => "Français",
            Locale::En => "English",
            Locale::De => "Deutsch",
            Locale::Es => "Español",
        }
    }

    /// Selects the locale from a raw `Cookie` header value. The first
    /// `bookie_lang` pair wins; an absent header, a missing cookie, or an
    /// invalid value all fall back to English.
    pub fn from_cookie(cookie_header: Option<&str>) -> Locale {
        let value = cookie_header.and_then(|header| {
            header.split(';').map(str::trim).find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                (name == LOCALE_COOKIE).then_some(value)
            })
        });
        value.and_then(Locale::parse).unwrap_or(Locale::En)
    }
}

impl Default for Locale {
    /// The fallback locale: English.
    fn default() -> Self {
        Locale::En
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_exact_lowercase_codes() {
        assert_eq!(Locale::parse("fr"), Some(Locale::Fr));
        assert_eq!(Locale::parse("en"), Some(Locale::En));
        assert_eq!(Locale::parse("de"), Some(Locale::De));
        assert_eq!(Locale::parse("es"), Some(Locale::Es));
    }

    #[test]
    fn parse_is_strict() {
        for invalid in [
            "",
            "FR",
            "En",
            "DE",
            " fr",
            "fr ",
            "fr-FR",
            "en-US",
            "de_DE",
            "english",
            "français",
            "es;",
        ] {
            assert_eq!(
                Locale::parse(invalid),
                None,
                "expected {invalid:?} to be rejected"
            );
        }
    }

    #[test]
    fn code_round_trips_through_parse() {
        for locale in Locale::ALL {
            assert_eq!(Locale::parse(locale.code()), Some(locale));
        }
    }

    #[test]
    fn codes_and_native_names() {
        assert_eq!(Locale::Fr.code(), "fr");
        assert_eq!(Locale::En.code(), "en");
        assert_eq!(Locale::De.code(), "de");
        assert_eq!(Locale::Es.code(), "es");
        assert_eq!(Locale::Fr.native_name(), "Français");
        assert_eq!(Locale::En.native_name(), "English");
        assert_eq!(Locale::De.native_name(), "Deutsch");
        assert_eq!(Locale::Es.native_name(), "Español");
    }

    #[test]
    fn default_locale_is_english() {
        assert_eq!(Locale::default(), Locale::En);
    }

    #[test]
    fn cookie_absent_falls_back_to_english() {
        assert_eq!(Locale::from_cookie(None), Locale::En);
    }

    #[test]
    fn cookie_without_bookie_lang_falls_back_to_english() {
        assert_eq!(Locale::from_cookie(Some("")), Locale::En);
        assert_eq!(
            Locale::from_cookie(Some("session=abc; theme=dark")),
            Locale::En
        );
    }

    #[test]
    fn cookie_with_invalid_value_falls_back_to_english() {
        assert_eq!(Locale::from_cookie(Some("bookie_lang")), Locale::En);
        assert_eq!(Locale::from_cookie(Some("bookie_lang=")), Locale::En);
        assert_eq!(Locale::from_cookie(Some("bookie_lang=FR")), Locale::En);
        assert_eq!(Locale::from_cookie(Some("bookie_lang=fr-FR")), Locale::En);
        assert_eq!(Locale::from_cookie(Some("bookie_lang= fr")), Locale::En);
    }

    #[test]
    fn cookie_selects_valid_locale() {
        assert_eq!(Locale::from_cookie(Some("bookie_lang=fr")), Locale::Fr);
        assert_eq!(Locale::from_cookie(Some("bookie_lang=en")), Locale::En);
        assert_eq!(Locale::from_cookie(Some("bookie_lang=de")), Locale::De);
        assert_eq!(Locale::from_cookie(Some("bookie_lang=es")), Locale::Es);
    }

    #[test]
    fn cookie_found_among_other_cookies() {
        assert_eq!(
            Locale::from_cookie(Some("session=abc; bookie_lang=de; theme=dark")),
            Locale::De
        );
    }

    #[test]
    fn cookie_name_must_match_exactly() {
        assert_eq!(Locale::from_cookie(Some("xbookie_lang=fr")), Locale::En);
        assert_eq!(
            Locale::from_cookie(Some("bookie_lang_extra=fr")),
            Locale::En
        );
    }

    #[test]
    fn first_bookie_lang_cookie_wins() {
        assert_eq!(
            Locale::from_cookie(Some("bookie_lang=fr; bookie_lang=de")),
            Locale::Fr
        );
    }
}
