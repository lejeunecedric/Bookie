//! D-09 video link generation (pure). Called at booking time; the result is
//! stored on the booking row. `jitsi` → `https://{jitsi_host default
//! meet.jit.si}/bookie-{slug}-{n}`; `custom` → template with `{code}` (random
//! alphanumeric via rand 0.10) and `{slug}`; `none` → no link.

use rand::RngExt;

/// Generate the video link for a fresh booking, per D-09.
pub fn video_url_for(
    video_mode: &str,
    jitsi_host: Option<&str>,
    video_url_template: Option<&str>,
    event_slug: &str,
) -> Option<String> {
    match video_mode {
        "jitsi" => {
            let host = jitsi_host.unwrap_or("meet.jit.si");
            let n: u32 = rand::rng().random_range(100_000..1_000_000);
            Some(format!("https://{host}/bookie-{event_slug}-{n}"))
        }
        "custom" => {
            let template = video_url_template?;
            let code = random_code(8);
            Some(
                template
                    .replace("{code}", &code)
                    .replace("{slug}", event_slug),
            )
        }
        // "none" and anything outside the locked vocab (config rejects it at
        // resolve anyway) produce no link.
        _ => None,
    }
}

fn random_code(len: usize) -> String {
    rand::rng()
        .sample_iter(rand::distr::Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitsi_default_host_and_room_shape() {
        let url = video_url_for("jitsi", None, None, "30min").unwrap();
        assert!(
            url.starts_with("https://meet.jit.si/bookie-30min-"),
            "unexpected jitsi url: {url}"
        );
        let suffix = url.rsplit('-').next().unwrap();
        assert_eq!(suffix.len(), 6, "room suffix must be a 6-digit number");
        assert!(suffix.chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn jitsi_custom_host_respected() {
        let url = video_url_for("jitsi", Some("meet.example.com"), None, "call").unwrap();
        assert!(url.starts_with("https://meet.example.com/bookie-call-"));
    }

    #[test]
    fn custom_template_placeholders() {
        let url = video_url_for(
            "custom",
            None,
            Some("https://meet.example.com/{slug}?r={code}"),
            "30min",
        )
        .unwrap();
        assert!(url.starts_with("https://meet.example.com/30min?r="));
        let code = url.split("?r=").nth(1).unwrap();
        assert_eq!(code.len(), 8, "code must be 8 alphanumeric chars: {code}");
        assert!(code.chars().all(|c| c.is_ascii_alphanumeric()));
        // codes differ between calls
        let url2 = video_url_for(
            "custom",
            None,
            Some("https://meet.example.com/{slug}?r={code}"),
            "30min",
        )
        .unwrap();
        assert_ne!(url, url2, "codes must be random per booking");
    }

    #[test]
    fn none_mode_has_no_link() {
        assert_eq!(video_url_for("none", None, None, "30min"), None);
    }
}
