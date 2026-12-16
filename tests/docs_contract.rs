//! Docs/config contract suite (plan 02-06, CAL-07 — provider reality).
//!
//! The Phase-2 docs promise is a contract: the README states the Google
//! bridge requirement up front (before Quickstart), docs/PROVIDERS.md is
//! the provider interop matrix with Infomaniak first-class, the manual
//! checklist is the Phase 2 exit criterion covering the three BOOK-06
//! states, and config.example.toml never documents an unimplemented key
//! (PD-22 defers `busy_cache_ttl_secs` to Phase 6 — the 300 s TTL ships
//! as a code constant and is documented in PROVIDERS.md instead).
//! These tests encode the plan's acceptance criteria as machine-checkable
//! assertions so doc drift fails the suite.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_file(rel: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{rel} must exist for the 02-06 docs contract: {e}"))
}

fn readme() -> String {
    repo_file("README.md")
}

fn providers_doc() -> String {
    repo_file("docs/PROVIDERS.md")
}

fn checklist() -> String {
    repo_file("docs/MANUAL-TEST-CHECKLIST.md")
}

/// (index, lowercase body) of the first heading satisfying `pred`, running
/// to the next top-level heading.
fn heading_and_section(text: &str, pred: impl Fn(&str) -> bool) -> (usize, String) {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|l| {
            let ll = l.to_ascii_lowercase();
            ll.starts_with('#') && pred(&ll)
        })
        .expect("no matching heading found");
    let mut end = lines.len();
    for (i, l) in lines.iter().enumerate().skip(start + 1) {
        if l.starts_with("## ") || l.starts_with("# ") {
            end = i;
            break;
        }
    }
    (start, lines[start..end].join("\n").to_ascii_lowercase())
}

// ── Task 1: README up-front Google-bridge statement ──────────────────────

/// CAL-07: the bridge statement is a dedicated section positioned BEFORE
/// the Quickstart heading (plan 02-06 acceptance: bridge line < quickstart
/// line — a passing mention buried elsewhere does not satisfy "up front").
#[test]
fn readme_google_bridge_section_comes_before_quickstart() {
    let text = readme();
    let (bridge_line, _) =
        heading_and_section(&text, |l| l.contains("google") && l.contains("bridge"));
    let (qs_line, _) = heading_and_section(&text, |l| l.contains("quick start"));
    assert!(
        bridge_line < qs_line,
        "the Google-bridge section (line {}) must come BEFORE Quick start (line {})",
        bridge_line + 1,
        qs_line + 1
    );
}

/// The bridge section must carry the CAL-07 facts: the bridge tools are
/// named, Bookie ships zero Google-specific code, stores no Google tokens,
/// and has no XOAUTH2 in v1 (research §6.1; locked product constraint).
#[test]
fn readme_bridge_section_states_the_cal07_facts() {
    let (_, section) =
        heading_and_section(&readme(), |l| l.contains("google") && l.contains("bridge"));
    for needle in [
        "vdirsyncer",
        "davx5",
        "no xoauth2 in v1",
        "zero google-specific code",
        "stores no google tokens",
    ] {
        assert!(
            section.contains(needle),
            "the bridge section must state {needle:?} (CAL-07)"
        );
    }
}

/// PD-7 (02-02): the README must document `bookie caldav-test` and its
/// Google-401 bridge hint so the documented escape matches the shipped CLI.
#[test]
fn readme_documents_caldav_test_and_the_google_401_hint() {
    let text = readme().to_ascii_lowercase();
    assert!(
        text.contains("caldav-test"),
        "README CLI docs must list `bookie caldav-test`"
    );
    assert!(
        text.contains("401"),
        "README must describe the Google-401 failure mode"
    );
    assert!(
        text.contains("hint"),
        "README must document the caldav-test bridge hint"
    );
}

/// PD-21 (doc layout): the README links the two Phase-2 docs.
#[test]
fn readme_links_the_phase2_docs() {
    let text = readme();
    assert!(
        text.contains("docs/PROVIDERS.md"),
        "README must link docs/PROVIDERS.md"
    );
    assert!(
        text.contains("docs/MANUAL-TEST-CHECKLIST.md"),
        "README must link docs/MANUAL-TEST-CHECKLIST.md"
    );
}

// ── Task 1: docs/PROVIDERS.md interop matrix ──────────────────────────────

/// The matrix exists with every research §2 row, Infomaniak first-class
/// (endpoint + application-password origin, ≥3 mentions), and Google
/// documented as bridge-only — never native (CAL-07).
#[test]
fn providers_doc_is_the_first_class_interop_matrix() {
    let text = providers_doc();
    let lower = text.to_ascii_lowercase();
    assert!(
        text.matches("Infomaniak").count() >= 3,
        "Infomaniak must be first-class (≥3 mentions)"
    );
    assert!(
        lower.contains("sync.infomaniak.com"),
        "missing the Infomaniak CalDAV endpoint"
    );
    assert!(
        lower.contains("config.infomaniak.com"),
        "missing where Infomaniak application passwords are generated"
    );
    for provider in [
        "nextcloud",
        "radicale",
        "fastmail",
        "icloud",
        "google",
        "zoho",
        "zimbra",
    ] {
        assert!(lower.contains(provider), "matrix must cover {provider}");
    }
    assert!(
        lower.contains("bridge-only"),
        "Google must be documented as bridge-only (CAL-07)"
    );
}

/// PD-22: the busy-cache TTL ships as a 300 s code constant and the doc
/// says so — the config key itself stays unimplemented and undocumented.
#[test]
fn providers_doc_documents_the_busy_cache_ttl_constant() {
    let lower = providers_doc().to_ascii_lowercase();
    assert!(
        lower.contains("busy-cache"),
        "the busy-cache TTL must be documented"
    );
    assert!(
        lower.contains("300"),
        "the TTL constant value (300 s) must appear"
    );
    assert!(lower.contains("ttl"), "it must be described as a TTL");
}

// ── Task 1: config.example.toml provider comments ─────────────────────────

/// PD-22: config.example.toml must NOT document the unimplemented
/// busy_cache_ttl_secs key, and its [[caldav]] comments must point at the
/// provider matrix and carry the Infomaniak credential shape.
#[test]
fn config_example_points_at_providers_and_omits_unimplemented_keys() {
    let text = repo_file("config.example.toml");
    let lower = text.to_ascii_lowercase();
    assert!(
        !lower.contains("busy_cache_ttl"),
        "PD-22: busy_cache_ttl_secs is deferred to Phase 6 — \
         config.example.toml must not document it"
    );
    assert!(
        lower.contains("docs/providers.md"),
        "[[caldav]] comments must point at docs/PROVIDERS.md"
    );
    assert!(
        lower.contains("infomaniak"),
        "[[caldav]] comments must carry the Infomaniak credential shape"
    );
    assert!(
        lower.contains("uppercase"),
        "the Infomaniak ID must be documented as UPPERCASE"
    );
}

// ── Task 2: docs/MANUAL-TEST-CHECKLIST.md — Phase 2 exit criterion ───────

/// The checklist exists and drives the shipped `bookie caldav-test` CLI
/// (plan acceptance: `grep -c "caldav-test"` ≥ 3).
#[test]
fn checklist_exists_and_drives_caldav_test() {
    let text = checklist();
    assert!(
        text.matches("caldav-test").count() >= 3,
        "checklist must reference `caldav-test` at least 3 times"
    );
}

/// Every documented provider gets its own section (plan acceptance:
/// case-insensitive section grep for Radicale, Nextcloud, Fastmail,
/// iCloud, Infomaniak, Google).
#[test]
fn checklist_has_a_section_per_provider() {
    let text = checklist();
    for provider in [
        "radicale",
        "nextcloud",
        "fastmail",
        "icloud",
        "infomaniak",
        "google",
    ] {
        let has_section = text
            .lines()
            .any(|l| l.starts_with('#') && l.to_ascii_lowercase().contains(provider));
        assert!(has_section, "checklist needs a {provider} section heading");
    }
}

/// Radicale is a dev-only interop target: pip-installed, never a Cargo
/// dependency (plan acceptance + research §7.2 "never add Radicale to
/// Cargo.toml").
#[test]
fn checklist_marks_radicale_dev_only() {
    let lower = checklist().to_ascii_lowercase();
    assert!(
        lower.contains("pip install radicale"),
        "checklist must show the pip install route for Radicale"
    );
    assert!(
        lower.contains("never a runtime dep"),
        "checklist must state Radicale is never a runtime dep"
    );
    let cargo = repo_file("Cargo.toml").to_ascii_lowercase();
    assert!(
        !cargo.contains("radicale") && !cargo.contains("vdirsyncer"),
        "radicale/vdirsyncer must never enter Cargo.toml"
    );
}

/// Google is documentation-check-only — no live test (CAL-07 bridge-only:
/// there is no Bookie-side Google code path to exercise live).
#[test]
fn checklist_google_section_is_docs_check_only() {
    let (_, section) = heading_and_section(&checklist(), |l| l.contains("google"));
    let s = section.to_ascii_lowercase();
    assert!(
        s.contains("documentation check"),
        "Google section must be a documentation check"
    );
    assert!(
        s.contains("no live test"),
        "Google section must state there is no live test"
    );
}

/// The checklist exercises all three BOOK-06 no-slot states (02-UI-SPEC):
/// unreachable (fail-closed, D-13), fully booked, and rules-excluded.
#[test]
fn checklist_covers_the_three_book06_states() {
    let lower = checklist().to_ascii_lowercase();
    for state in [
        "calendar temporarily unavailable",
        "fully booked",
        "no availability",
    ] {
        assert!(
            lower.contains(state),
            "checklist must cover the {state:?} state"
        );
    }
    assert!(
        lower.contains("zero slots"),
        "the unreachable state must be checked as zero slots (D-13)"
    );
}
