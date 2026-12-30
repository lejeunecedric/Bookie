//! Docs/config contract suite (plan 02-06, CAL-07 — provider reality).
//!
//! The Phase-2 docs promise is a contract: the README presents Calendar
//! connection options for Google/Microsoft before Quickstart, while
//! docs/PROVIDERS.md retains the detailed Google bridge-only constraints.
//! The provider matrix keeps Infomaniak first-class, and the manual
//! checklist is the Phase 2 exit criterion covering the three BOOK-06
//! states, and config.example.toml never documents an unimplemented key
//! (PD-22 defers `busy_cache_ttl_secs` to Phase 6 — the 300 s TTL ships
//! as a code constant and is documented in PROVIDERS.md instead).
//! These tests encode the plan's acceptance criteria as machine-checkable
//! assertions so doc drift fails the suite. Phase 8 (08-06) adds the SMTP
//! operations contract: legacy import is not runtime configuration, and the
//! admin, key, transport, network, outbox, recovery and staging promises stay
//! aligned with the shipped technical markers.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_file(rel: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{rel} must exist for the docs contract: {e}"))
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

fn deploy_doc() -> String {
    repo_file("docs/DEPLOY.md")
}

fn service_unit() -> String {
    repo_file("deploy/bookie.service")
}

fn live_smtp_source() -> String {
    repo_file("tests/smtp_live.rs")
}

/// Normalize presentation markup and line wrapping, but retain technical
/// punctuation such as `[smtp]`, CIDR slashes and `delivery_verified=false`.
fn normalize(text: &str) -> String {
    text.to_ascii_lowercase()
        .replace(['`', '*'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn assert_all_markers(text: &str, markers: &[&str], context: &str) {
    let haystack = normalize(text);
    for marker in markers {
        assert!(
            haystack.contains(&normalize(marker)),
            "{context} must contain technical marker {marker:?}"
        );
    }
}

fn assert_any_marker(text: &str, markers: &[&str], context: &str) {
    let haystack = normalize(text);
    assert!(
        markers
            .iter()
            .any(|marker| haystack.contains(&normalize(marker))),
        "{context} must contain one of these equivalent markers: {markers:?}"
    );
}

fn assert_admin_username_contract(text: &str, context: &str) {
    assert_all_markers(
        text,
        &[
            "bookie__admin__username",
            "username",
            "password",
            "absent",
            "blank",
        ],
        context,
    );
    assert_any_marker(
        text,
        &["required", "both"],
        &format!("{context} required admin username"),
    );
    assert_any_marker(
        text,
        &["disabled", "disables", "fail-closed"],
        &format!("{context} blank-username fail-closed behavior"),
    );
}

fn assert_blank_parsing_contract(text: &str, context: &str) {
    // TOML examples carry a leading `#` on every wrapped line. Remove only
    // those presentation prefixes before matching field-specific prose.
    let uncommented = text
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            trimmed
                .strip_prefix("# ")
                .or_else(|| trimmed.strip_prefix('#'))
                .unwrap_or(trimmed)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = uncommented.as_str();
    assert_all_markers(
        text,
        &[
            "blank",
            "username",
            "password",
            "host",
            "from",
            "port",
            "allow_private",
            "587",
            "false",
            "partial",
            "nonempty",
            "before",
        ],
        context,
    );
    assert_any_marker(
        text,
        &["count as absent", "are absent"],
        &format!("{context} blank username/password handling"),
    );
    assert_any_marker(
        text,
        &[
            "blank host/from strings are missing required fields",
            "blank host/from values are missing required values",
        ],
        &format!("{context} blank host/FROM handling"),
    );
    assert_any_marker(
        text,
        &[
            "blank port/allow_private strings are invalid",
            "blank port or allow_private values are invalid",
        ],
        &format!("{context} blank port/allow_private handling"),
    );
    assert_any_marker(
        text,
        &["absent/null", "omitted/null"],
        &format!("{context} omitted/null defaults"),
    );
    assert_any_marker(
        text,
        &["all-null/blank", "entirely blank", "all null/blank"],
        &format!("{context} all-blank no-op precedence"),
    );
}

fn assert_admin_blank_password_contract(text: &str, context: &str) {
    assert_all_markers(
        text,
        &[
            "password",
            "username",
            "nonblank",
            "old secret",
            "blank username",
            "refused",
            "clear-auth",
        ],
        context,
    );
    assert_any_marker(
        text,
        &["empty password", "blank password", "zero-length"],
        &format!("{context} blank admin password"),
    );
    let preservation = text
        .split("\n\n")
        .find(|paragraph| {
            let normalized = normalize(paragraph);
            [
                "preserves the existing secret",
                "preserves the old secret",
                "preserve/decrypt the existing secret",
            ]
            .iter()
            .any(|marker| normalized.contains(*marker))
        })
        .unwrap_or_else(|| panic!("{context} must document nonblank-username secret preservation"));
    assert_all_markers(
        preservation,
        &["nonblank", "username"],
        &format!("{context} nonblank-username secret preservation"),
    );
    assert_any_marker(
        preservation,
        &["old secret", "existing secret"],
        &format!("{context} preserved secret wording"),
    );
    assert_any_marker(
        text,
        &[
            "no old secret exists",
            "without an old secret",
            "when no old secret exists",
        ],
        &format!("{context} missing-old-secret rejection"),
    );
}

fn assert_smtp_key_path_and_permission_wording(text: &str, context: &str) {
    assert!(
        !normalize(text).contains("/etc/bookie/smtp-key"),
        "{context} must not restore the obsolete /etc/bookie/smtp-key path"
    );
    for line in text.lines() {
        let normalized = normalize(line);
        if normalized.contains("bookie_smtp_key_file=") {
            assert!(
                normalized.contains("bookie_smtp_key_file=/etc/bookie/bookie-smtp-key"),
                "{context} must standardize direct key files on /etc/bookie/bookie-smtp-key: {line}"
            );
        }
        if normalized.contains("loadcredential=bookie-smtp-key:") {
            assert!(
                normalized.contains("loadcredential=bookie-smtp-key:/etc/bookie/bookie-smtp-key"),
                "{context} must standardize the credential source path: {line}"
            );
        }
    }

    for paragraph in text.split("\n\n") {
        let normalized = normalize(paragraph);
        let key_context = normalized.contains("smtp key")
            || normalized.contains("key file")
            || normalized.contains("bookie-smtp-key");
        if !key_context {
            continue;
        }
        if normalized.contains("acl") {
            assert_any_marker(
                paragraph,
                &[
                    "no acl",
                    "never",
                    "without",
                    "do not",
                    "not recommended",
                    "not use",
                ],
                &format!("{context} obsolete ACL key advice"),
            );
        }
        if normalized.contains("root-owned") || normalized.contains("root owned") {
            assert_any_marker(
                paragraph,
                &[
                    "do not",
                    "never",
                    "without",
                    "instead",
                    "not root-owned",
                    "not root owned",
                ],
                &format!("{context} obsolete root-owned direct-key advice"),
            );
        }
        if normalized.contains("0640") {
            assert_any_marker(
                paragraph,
                &["never", "not for", "config/env", "environmentfile"],
                &format!("{context} 0640 must not be recommended for an SMTP key"),
            );
        }
    }
}

fn assert_no_sighup_reload(text: &str, context: &str) {
    let normalized = normalize(text);
    assert!(
        !normalized.contains("execreload") && !normalized.contains("kill -hup"),
        "{context} must not restore ExecReload/SIGHUP configuration reloads"
    );
}

fn markdown_heading_level(line: &str) -> Option<usize> {
    let level = line.chars().take_while(|c| *c == '#').count();
    (level > 0 && line[level..].starts_with(' ')).then_some(level)
}

fn is_fence(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}

/// (index, lowercase body) of the first heading satisfying `pred`, running
/// to the next heading of the same or a higher level. Fenced shell comments
/// beginning with `#` are code, not Markdown headings.
fn heading_and_section(text: &str, pred: impl Fn(&str) -> bool) -> (usize, String) {
    let lines: Vec<&str> = text.lines().collect();
    let mut in_fence = false;
    let mut start = None;
    let mut start_level = 0;
    for (index, line) in lines.iter().enumerate() {
        if is_fence(line) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(level) = markdown_heading_level(line) {
            let lowercase = line.to_ascii_lowercase();
            if pred(&lowercase) {
                start = Some(index);
                start_level = level;
                break;
            }
        }
    }
    let start = start.expect("no matching heading found");

    let mut end = lines.len();
    in_fence = false;
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        if is_fence(line) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if markdown_heading_level(line).is_some_and(|level| level <= start_level) {
            end = index;
            break;
        }
    }
    (start, lines[start..end].join("\n").to_ascii_lowercase())
}

/// Collect literal call arguments and count dynamic calls. Function
/// declarations are skipped; normal rustfmt whitespace is accepted.
fn literal_call_names(source: &str, needle: &str) -> Result<(Vec<String>, usize), String> {
    let mut names = Vec::new();
    let mut dynamic = 0;
    for (index, _) in source.match_indices(needle) {
        if source[..index].trim_end().ends_with("fn") {
            continue;
        }
        let invalid = || format!("unsupported call to {needle} at byte {index}");
        let mut rest = &source[index + needle.len()..];
        if needle == "env::var"
            && let Some(after_os) = rest.strip_prefix("_os")
        {
            rest = after_os;
        }
        rest = rest.trim_start();
        let Some(after_open) = rest.strip_prefix('(') else {
            return Err(invalid());
        };
        rest = after_open.trim_start();
        if let Some(after_quote) = rest.strip_prefix('"') {
            let Some(end) = after_quote.find('"') else {
                return Err(invalid());
            };
            names.push(after_quote[..end].to_string());
        } else {
            dynamic += 1;
        }
    }
    Ok((names, dynamic))
}

/// Direct env literals plus literal required_var call sites are allowlisted.
/// Exactly one dynamic env lookup is permitted: required_var's `var(name)`.
fn live_env_names(source: &str) -> Result<Vec<String>, String> {
    let (mut names, dynamic_env) = literal_call_names(source, "env::var")?;
    let (required_names, dynamic_required) = literal_call_names(source, "required_var")?;
    if dynamic_env != 1 || dynamic_required != 0 {
        return Err(format!(
            "expected only required_var's dynamic env lookup; found env={dynamic_env}, required_var={dynamic_required}"
        ));
    }
    names.extend(required_names);
    names.sort();
    names.dedup();
    Ok(names)
}

/// Return one top-level function through the next function/attribute. This
/// keeps implementation assertions scoped instead of matching doc comments.
fn function_source<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("missing function signature {signature:?}"));
    let body = &source[start..];
    let next_fn = body[signature.len()..]
        .find("\nfn ")
        .map(|index| signature.len() + index);
    let next_attribute = body[signature.len()..]
        .find("\n#[")
        .map(|index| signature.len() + index);
    let end = match (next_fn, next_attribute) {
        (Some(left), Some(right)) => left.min(right),
        (Some(index), None) | (None, Some(index)) => index,
        (None, None) => body.len(),
    };
    &body[..end]
}

// ── Task 1: README up-front calendar-connection guidance ─────────────────

const EXPECTED_CALENDAR_CONNECTION_SECTION: &str = concat!(
    "## Calendar connection\n",
    "\n",
    "For Nextcloud, Radicale, Fastmail, iCloud, Infomaniak and other CalDAV servers, see the [provider guide](docs/PROVIDERS.md) for endpoints, authentication and compatibility notes.\n",
    "If you're using Google or Microsoft, you do have self-booking features available, but if you want the polished look of Bookie, you will have to find CalDAV bridges to connect to.\n",
    "\n",
);

#[test]
fn readme_calendar_connection_matches_the_user_selected_wording_exactly() {
    let text = readme();
    let start = text
        .find("## Calendar connection")
        .expect("README must contain the Calendar connection section");
    let quick_start = text[start..]
        .find("## Quick start")
        .map(|offset| start + offset)
        .expect("README Calendar connection section must be followed by Quick start");

    assert_eq!(
        &text[start..quick_start],
        EXPECTED_CALENDAR_CONNECTION_SECTION,
        "README Calendar connection wording must remain exactly the user-selected text"
    );
}

/// CAL-07: calendar connection guidance is a dedicated section positioned
/// BEFORE Quickstart, so Google/Microsoft users see the CalDAV bridge
/// requirement before setting up Bookie.
#[test]
fn readme_calendar_connection_section_comes_before_quickstart() {
    let text = readme();
    let (connection_line, _) = heading_and_section(&text, |l| l.contains("calendar connection"));
    let (qs_line, _) = heading_and_section(&text, |l| l.contains("quick start"));
    assert!(
        connection_line < qs_line,
        "the Calendar connection section (line {}) must come BEFORE Quick start (line {})",
        connection_line + 1,
        qs_line + 1
    );
}

/// The README stays provider-neutral: it names Google and Microsoft and
/// explains that the full Bookie experience uses a CalDAV bridge. Detailed
/// Google-only facts remain covered against docs/PROVIDERS.md below.
#[test]
fn readme_calendar_connection_states_the_cal07_facts() {
    let (_, section) = heading_and_section(&readme(), |l| l.contains("calendar connection"));
    for needle in [
        "google",
        "microsoft",
        "caldav",
        "bridge",
        "docs/providers.md",
    ] {
        assert!(
            section.contains(needle),
            "the Calendar connection section must state {needle:?} (CAL-07)"
        );
    }
}

/// PD-7 (02-02): the README must document `bookie caldav-test` and link the
/// provider guide so the documented diagnostic path matches the shipped CLI.
#[test]
fn readme_documents_caldav_test_and_provider_guide() {
    let text = readme().to_ascii_lowercase();
    assert!(
        text.contains("caldav-test"),
        "README CLI docs must list `bookie caldav-test`"
    );
    assert!(
        text.contains("docs/providers.md"),
        "README must link the provider guide for CalDAV diagnostics"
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

// ── Task 08-06: SMTP operations and migration contracts ───────────────────

#[test]
fn legacy_smtp_import_is_one_time_unverified_and_not_runtime_configuration() {
    for (name, text) in [
        ("config.example.toml", repo_file("config.example.toml")),
        ("README.md", readme()),
        ("docs/DEPLOY.md", deploy_doc()),
    ] {
        assert_all_markers(
            &text,
            &[
                "[smtp]",
                "legacy",
                "import",
                "smtp_legacy_imported",
                "delivery_verified=false",
                "/admin/smtp",
                "pending",
                "empty",
                "partial",
                "malformed",
                "invalid",
                "boot",
                "calendar",
                "existing",
            ],
            name,
        );
        assert_any_marker(
            &text,
            &["retry", "retried", "retries", "retryable"],
            &format!("{name} retryable legacy import contract"),
        );
        assert_any_marker(
            &text,
            &["overwrite", "overwrites", "overwritten"],
            &format!("{name} admin-row preservation contract"),
        );
        assert_any_marker(
            &text,
            &[
                "sends nothing",
                "send nothing",
                "send no test",
                "sends no test",
                "no email during import",
            ],
            &format!("{name} no-send import contract"),
        );
    }

    for (name, text) in [
        ("config.example.toml", repo_file("config.example.toml")),
        ("README.md", readme()),
        ("docs/DEPLOY.md", deploy_doc()),
        ("docs/MANUAL-TEST-CHECKLIST.md", checklist()),
    ] {
        assert_blank_parsing_contract(&text, &format!("{name} exact blank parsing"));
    }

    let unit = service_unit();
    assert_all_markers(
        &unit,
        &[
            "bookie__smtp__",
            "only",
            "legacy",
            "import",
            "never",
            "runtime",
            "/admin/smtp",
            "remove legacy smtp plaintext",
            "rotate",
        ],
        "deploy/bookie.service legacy-env contract",
    );
}

#[test]
fn obsolete_smtp_runtime_advice_is_absent() {
    for (name, text) in [
        ("config.example.toml", repo_file("config.example.toml")),
        ("README.md", readme()),
        ("docs/DEPLOY.md", deploy_doc()),
        ("docs/MANUAL-TEST-CHECKLIST.md", checklist()),
        ("deploy/bookie.service", service_unit()),
        ("tests/smtp_live.rs", live_smtp_source()),
    ] {
        assert!(
            !normalize(&text).contains("use [smtp] for email"),
            "{name} must not restore the obsolete 'Use [smtp] for email' advice"
        );

        // A negated migration warning is valid; an affirmative runtime
        // fallback recommendation is not. Check paragraphs so line wrapping
        // and reasonable alternative wording do not make this test brittle.
        for paragraph in text.split("\n\n") {
            let normalized = normalize(paragraph);
            if normalized.contains("runtime fallback") {
                assert_any_marker(
                    paragraph,
                    &["never", "not read", "not a runtime", "no runtime", "is not"],
                    &format!("{name} runtime-fallback wording"),
                );
            }
        }
    }
}

#[test]
fn admin_smtp_test_precedes_replacement_and_activates_the_tested_snapshot() {
    for (name, text, heading) in [
        ("README.md", readme(), "smtp email operations"),
        (
            "docs/DEPLOY.md",
            deploy_doc(),
            "smtp operation and migration",
        ),
    ] {
        let (_, section) = heading_and_section(&text, |line| line.contains(heading));
        assert_all_markers(
            &section,
            &[
                "/admin/smtp",
                "from",
                "delivery_verified=true",
                "previous",
                "active",
                "exact",
                "snapshot",
                "outbox",
                "then",
            ],
            &format!("{name} admin test-save contract"),
        );
        assert_any_marker(
            &section,
            &["test-save", "test and save", "tester et enregistrer"],
            &format!("{name} admin test action"),
        );
        assert_any_marker(
            &section,
            &[
                "self-addressed",
                "self addressed",
                "from and to the same",
                "same canonical from",
                "addressed to the candidate from",
            ],
            &format!("{name} self-addressed admin test"),
        );
        assert_any_marker(
            &section,
            &["failed test leaves", "on test failure", "test failure"],
            &format!("{name} failed-test rollback contract"),
        );
        assert_any_marker(
            &section,
            &["before replacing", "before replacement", "on success"],
            &format!("{name} test-before-replacement ordering"),
        );
    }

    for (name, text) in [
        ("README.md", readme()),
        ("docs/DEPLOY.md", deploy_doc()),
        ("docs/MANUAL-TEST-CHECKLIST.md", checklist()),
    ] {
        assert_admin_username_contract(&text, &format!("{name} admin login prerequisites"));
        assert_admin_blank_password_contract(&text, &format!("{name} blank admin password"));
    }

    let deploy = deploy_doc();
    let (_, docker_section) = heading_and_section(&deploy, |line| line.contains("docker"));
    assert_all_markers(
        &docker_section,
        &[
            "bookie__admin__username",
            "bookie__admin__password_hash",
            "<admin_username>",
            "both are required",
            "absent/blank username",
        ],
        "docs/DEPLOY.md Docker run example admin credentials",
    );

    for (name, text) in [
        ("docs/DEPLOY.md", deploy_doc()),
        ("docs/MANUAL-TEST-CHECKLIST.md", checklist()),
    ] {
        assert_all_markers(
            &text,
            &["nonblank password", "requires a nonblank username"],
            &format!("{name} nonblank password/username pairing"),
        );
    }
}

#[test]
fn dedicated_smtp_key_provisioning_is_documented_and_unit_credential_stays_optional() {
    for (name, text) in [
        ("config.example.toml", repo_file("config.example.toml")),
        ("README.md", readme()),
        ("docs/DEPLOY.md", deploy_doc()),
        ("docs/MANUAL-TEST-CHECKLIST.md", checklist()),
        ("deploy/bookie.service", service_unit()),
    ] {
        assert_all_markers(
            &text,
            &[
                "/etc/bookie/bookie-smtp-key",
                "bookie_smtp_key_file",
                "bookie-smtp-key",
                "systemd credential",
                "direct",
                "root:root",
                "runtime identity",
                "0600",
                "32 raw bytes",
                "64 hex",
            ],
            &format!("{name} SMTP key provisioning profiles"),
        );
        assert_any_marker(
            &text,
            &["bookie:bookie", "65534", "uid/gid 65534"],
            &format!("{name} runtime-owned direct key profile"),
        );
        assert_smtp_key_path_and_permission_wording(&text, &format!("{name} SMTP key files"));
    }

    for (name, text) in [
        ("config.example.toml", repo_file("config.example.toml")),
        ("README.md", readme()),
        ("docs/DEPLOY.md", deploy_doc()),
    ] {
        assert_all_markers(
            &text,
            &["bookie-smtp-password-v1", "caldav"],
            &format!("{name} dedicated SMTP AAD"),
        );
        assert_any_marker(
            &text,
            &["unchanged", "independent", "do not reuse or change"],
            &format!("{name} CalDAV crypto independence"),
        );
    }

    let unit = service_unit();
    assert_all_markers(
        &unit,
        &[
            "loadcredential=bookie-smtp-key:/etc/bookie/bookie-smtp-key",
            "root:root",
            "bookie:bookie",
            "0600",
            "bookie-smtp-password-v1",
            "caldav",
        ],
        "deploy/bookie.service SMTP key contract",
    );
    let (_, docker_section) = heading_and_section(&deploy_doc(), |line| line.contains("docker"));
    assert_all_markers(
        &docker_section,
        &["/etc/bookie/bookie-smtp-key", "65534:65534", "0600"],
        "docs/DEPLOY.md scratch direct-key ownership",
    );
    let credential_lines: Vec<&str> = unit
        .lines()
        .filter(|line| normalize(line).contains("loadcredential=bookie-smtp-key:"))
        .collect();
    assert!(
        !credential_lines.is_empty(),
        "deploy/bookie.service must show the bookie-smtp-key LoadCredential example"
    );
    for line in credential_lines {
        assert!(
            line.trim_start().starts_with('#'),
            "the example LoadCredential must remain commented until its source exists: {line}"
        );
    }
}

#[test]
fn smtp_key_rotation_and_wrong_key_recovery_are_explicit() {
    for (name, text, heading) in [
        ("README.md", readme(), "smtp email operations"),
        ("docs/DEPLOY.md", deploy_doc(), "smtp key"),
    ] {
        let (_, section) = heading_and_section(&text, |line| line.contains(heading));
        assert_all_markers(
            &section,
            &[
                "wrong key",
                "restore",
                "restart",
                "systemctl restart bookie",
                "nonblank",
                "nonblank username",
                "clear-auth",
                "clear",
                "pending",
                "calendar",
                "rotation",
                "snapshot",
            ],
            &format!("{name} SMTP key recovery"),
        );
        assert_any_marker(
            &section,
            &[
                "blank admin password",
                "empty-password preservation",
                "blank password",
            ],
            &format!("{name} blank-password wrong-key limitation"),
        );
    }

    for (name, text) in [
        ("config.example.toml", repo_file("config.example.toml")),
        ("README.md", readme()),
        ("docs/DEPLOY.md", deploy_doc()),
        ("docs/MANUAL-TEST-CHECKLIST.md", checklist()),
        ("deploy/bookie.service", service_unit()),
    ] {
        assert_no_sighup_reload(&text, name);
    }
    let unit = service_unit();
    assert_all_markers(
        &unit,
        &["systemctl restart bookie", "no sighup reload"],
        "deploy/bookie.service restart-only recovery",
    );
    for line in unit
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
    {
        assert!(
            !normalize(line).contains("sighup"),
            "active systemd directives must not use SIGHUP: {line}"
        );
    }
    assert_all_markers(
        &checklist(),
        &[
            "no application reload alternative",
            "systemctl restart bookie",
        ],
        "checklist restart-only key recovery",
    );

    // The deployment guide owns these operational details; the README may
    // summarize recovery without duplicating every residual limitation.
    let (_, deploy_section) = heading_and_section(&deploy_doc(), |line| line.contains("smtp key"));
    assert_all_markers(
        &deploy_section,
        &[
            "not automatically re-encrypt",
            "in-memory snapshots",
            "replacement or restart",
        ],
        "docs/DEPLOY.md SMTP rotation residual limitations",
    );
}

#[test]
fn smtp_starttls_global_deadline_and_detached_dns_contract_is_documented() {
    for (name, text) in [("README.md", readme()), ("docs/DEPLOY.md", deploy_doc())] {
        let (_, section) = heading_and_section(&text, |line| line.contains("starttls"));
        assert_all_markers(
            &section,
            &[
                "starttls",
                "rustls",
                "587",
                "30",
                "default",
                "deadline",
                "dns",
                "detached",
                "authentication",
                "data",
                "final response",
                "pin",
                "send",
                "465",
                "plaintext",
                "public",
                "root",
            ],
            &format!("{name} SMTP transport deadline contract"),
        );
        assert_any_marker(
            &section,
            &["connect", "connection"],
            &format!("{name} deadline connect phase"),
        );
        assert_any_marker(
            &section,
            &["not supported", "unsupported", "never"],
            &format!("{name} implicit-TLS/plaintext prohibition"),
        );
        assert_any_marker(
            &section,
            &[
                "no subsequent pin",
                "no later pin",
                "without any later pin",
                "without subsequent pin",
            ],
            &format!("{name} detached-DNS post-expiry prohibition"),
        );
        assert_any_marker(
            &section,
            &[
                "without a second resolution",
                "without second resolution",
                "no second resolution",
            ],
            &format!("{name} pinned-connection rule"),
        );
    }

    let (_, deploy_section) = heading_and_section(&deploy_doc(), |line| line.contains("starttls"));
    assert_all_markers(
        &deploy_section,
        &[
            "spawn_blocking",
            "tosocketaddrs",
            "blocking",
            "original host",
            "sni",
            "no cross-ip retry",
        ],
        "docs/DEPLOY.md blocking DNS and pinned-TLS implementation contract",
    );
    let (_, readme_section) = heading_and_section(&readme(), |line| line.contains("starttls"));
    assert_any_marker(
        &readme_section,
        &["blocking dns", "spawn_blocking"],
        "README.md blocking DNS contract",
    );
}

#[test]
fn smtp_network_policy_covers_essential_lan_and_always_forbidden_ranges() {
    let (_, section) =
        heading_and_section(&deploy_doc(), |line| line.contains("smtp network policy"));
    assert_all_markers(
        &section,
        &[
            "allow_private=false",
            "allow_private=true",
            "default-deny",
            "always blocked",
            // Complete, small opt-in LAN set; no CalDAV-wide allowance.
            "10.0.0.0/8",
            "127.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "100.64.0.0/10",
            "::1/128",
            "fc00::/7",
            // Representatives of each essential always-denied category. This
            // intentionally does not duplicate every special-purpose CIDR.
            "0.0.0.0/8",
            "169.254.0.0/16",
            "100.100.100.200/32",
            "192.0.0.0/24",
            "192.0.2.0/24",
            "198.18.0.0/15",
            "224.0.0.0/4",
            "240.0.0.0/4",
            "255.255.255.255/32",
            "::/128",
            "fd00:ec2::254/128",
            "2001:db8::/32",
            "fe80::/10",
            "ff00::/8",
            "2000::/3",
            "::ffff:",
            "normalized",
            "every address",
            "whole answer",
            "before",
            "lan opt-in",
        ],
        "docs/DEPLOY.md §8.5 SMTP network policy",
    );
    assert_any_marker(
        &section,
        &[
            "any single offender rejects",
            "any offender rejects",
            "empty answer",
        ],
        "docs/DEPLOY.md all-resolved-addresses rule",
    );
    assert_any_marker(
        &section,
        &[
            "denied despite being inside",
            "deny before lan",
            "classification runs before",
        ],
        "docs/DEPLOY.md always-denied precedence over LAN opt-in",
    );

    let (_, readme_section) = heading_and_section(&readme(), |line| line.contains("starttls"));
    assert_all_markers(
        &readme_section,
        &[
            "allow_private",
            "false",
            "default-deny",
            "every resolved address",
            "ipv4-mapped",
            "normalization",
            "pinned",
            "without a second resolution",
            "docs/deploy.md",
            "lan ranges",
            "always-forbidden",
        ],
        "README.md SMTP network summary",
    );
}

#[test]
fn smtp_outbox_quotas_and_unverified_guard_are_documented() {
    let (_, deploy_section) =
        heading_and_section(&deploy_doc(), |line| line.contains("outbox quotas"));
    let (_, checklist_section) =
        heading_and_section(&checklist(), |line| line.contains("smtp admin"));

    for (name, section) in [
        ("docs/DEPLOY.md §8.6", deploy_section.as_str()),
        (
            "docs/MANUAL-TEST-CHECKLIST.md §8",
            checklist_section.as_str(),
        ),
    ] {
        assert_all_markers(
            section,
            &[
                "25",
                "50",
                "calendar",
                "email",
                "quota",
                "delivery_verified=false",
                "pending",
                "attempts",
                "retry",
                "unchanged",
            ],
            &format!("{name} outbox quota/guard contract"),
        );
        assert!(
            normalize(section).matches("25").count() >= 2,
            "{name} must state both sides of the 25/25 reservation"
        );
        assert_any_marker(
            section,
            &[
                "25/25",
                "25 calendar / 25 email",
                "25 calendar/25 email",
                "25 calendar and 25 email",
                "25 calendar /25 email",
                "25 calendar/ 25 email",
            ],
            &format!("{name} 25/25 category quota"),
        );
        assert_any_marker(
            section,
            &["unused quota", "reliquat", "remainder"],
            &format!("{name} dynamic remainder rule"),
        );
        assert_any_marker(
            section,
            &["dynamically", "dynamic"],
            &format!("{name} dynamic quota filling"),
        );
        assert_any_marker(
            section,
            &[
                "at most 50",
                "capped at 50",
                "cap at 50",
                "maximum 50",
                "total maximal 50",
            ],
            &format!("{name} 50-row pass ceiling"),
        );
    }

    assert_all_markers(
        &deploy_section,
        &["before any claim", "undecryptable", "calendar rows only"],
        "docs/DEPLOY.md pre-claim SMTP guard",
    );
}

#[test]
fn smtp_clears_and_post_commit_crash_recovery_are_explicit() {
    let readme_text = readme();
    let (_, readme_section) =
        heading_and_section(&readme_text, |line| line.contains("smtp email operations"));
    let (_, deploy_section) = heading_and_section(&deploy_doc(), |line| line.contains("crash"));

    for (name, section) in [
        ("README.md", readme_section.as_str()),
        ("docs/DEPLOY.md §8.7", deploy_section.as_str()),
    ] {
        assert_all_markers(
            section,
            &[
                "clear-auth",
                "clear",
                "username",
                "password",
                "host",
                "port",
                "from",
                "allow_private",
                "preserve",
                "unverified",
                "delete",
                "singleton",
                "send",
                "key",
            ],
            &format!("{name} explicit-clear contract"),
        );
        assert_any_marker(
            section,
            &["anti-reimport", "smtp_legacy_imported"],
            &format!("{name} clear anti-reimport marker"),
        );
        assert_any_marker(
            section,
            &[
                "no old key",
                "require no old",
                "without the old key",
                "without old key",
                "needs no key",
            ],
            &format!("{name} clear without old key"),
        );
        assert_any_marker(
            section,
            &["sends nothing", "send nothing", "no email"],
            &format!("{name} no-send clear contract"),
        );
    }

    assert_all_markers(
        &deploy_section,
        &[
            "crash",
            "commit",
            "ram",
            "swap",
            "restart",
            "committed db state",
            "panic",
            "old snapshot",
            "outbox",
        ],
        "docs/DEPLOY.md post-commit/pre-swap crash window",
    );
    assert_any_marker(
        &deploy_section,
        &[
            "committed-state recovery",
            "committed-state restart recovery",
            "restart proves committed",
        ],
        "docs/DEPLOY.md committed-state restart evidence",
    );
    assert_any_marker(
        &deploy_section,
        &[
            "not a real panic",
            "remains unrun",
            "panic scenario remains unrun",
            "not run",
        ],
        "docs/DEPLOY.md post-commit panic remains unrun",
    );
    assert_any_marker(
        &deploy_section,
        &["no application reload", "use restart", "restart-only"],
        "docs/DEPLOY.md restart-only recovery",
    );
    assert_any_marker(
        &deploy_section,
        &[
            "no distributed db + ram transaction",
            "not a distributed",
            "no distributed",
        ],
        "docs/DEPLOY.md honest DB+RAM atomicity limitation",
    );
    assert_any_marker(
        &deploy_section,
        &[
            "already-running drain",
            "drain that already cloned",
            "already-started drain",
            "in-flight",
        ],
        "docs/DEPLOY.md in-flight drain limitation",
    );
    assert_all_markers(
        &readme_text,
        &["crash-recovery", "docs/deploy.md"],
        "README.md crash-recovery pointer",
    );

    let (_, checklist_section) =
        heading_and_section(&checklist(), |line| line.contains("smtp admin"));
    assert_all_markers(
        &checklist_section,
        &[
            "clear-auth",
            "clear",
            "restart",
            "no legacy reimport",
            "post-commit/pre-swap",
            "panic",
            "committed db state",
            "not run",
            "outbox",
        ],
        "docs/MANUAL-TEST-CHECKLIST.md clear/restart recovery steps",
    );
    assert_any_marker(
        &checklist_section,
        &[
            "committed-state restart recovery",
            "committed-state recovery",
            "restart loading the committed",
        ],
        "checklist committed-state restart evidence",
    );
    assert_any_marker(
        &checklist_section,
        &[
            "without an approved fault-injection hook",
            "without a hook",
            "no approved fault-injection hook",
        ],
        "checklist panic requires an approved hook",
    );
    assert_any_marker(
        &checklist_section,
        &[
            "must not be marked as coverage",
            "do not claim real panic coverage",
            "must not claim",
            "do not claim",
        ],
        "checklist restart is not panic coverage",
    );

    for (name, section) in [
        ("docs/DEPLOY.md", deploy_section.as_str()),
        ("docs/MANUAL-TEST-CHECKLIST.md", checklist_section.as_str()),
    ] {
        for paragraph in section.split("\n\n") {
            let normalized = normalize(paragraph);
            if normalized.contains("fault-injection") || normalized.contains("fault injection") {
                assert_any_marker(
                    paragraph,
                    &[
                        "not run",
                        "remains unrun",
                        "without an approved",
                        "must not",
                        "do not claim",
                        "not a real panic",
                    ],
                    &format!("{name} honest post-commit panic evidence"),
                );
            }
        }
    }
}

#[test]
fn smtp_staging_checklist_separates_approval_placeholders_and_user_credentials() {
    let checklist_text = checklist();
    let (_, section) = heading_and_section(&checklist_text, |line| line.contains("smtp admin"));
    assert_all_markers(
        &section,
        &[
            "<approbation_deploiement>",
            "<smtp_host>",
            "<smtp_port>",
            "<from_canonique>",
            "<username>",
            "<password>",
            "/etc/bookie/bookie-smtp-key",
            "staging",
            "disposable",
            "rollback",
            "not run",
            "secure channel",
            "verification time",
            "artifacts",
            "never",
        ],
        "docs/MANUAL-TEST-CHECKLIST.md §8 staging safety contract",
    );
    assert_any_marker(
        &section,
        &[
            "separate deployment approval",
            "separate approval",
            "approbation de déploiement séparée",
        ],
        "checklist separate deployment approval",
    );
    assert_any_marker(
        &section,
        &[
            "the user supplies",
            "user-supplied",
            "provided by the user",
            "supplied by the user",
        ],
        "checklist user-supplied SMTP server and credentials",
    );
    assert_any_marker(
        &section,
        &[
            "actual observation",
            "code inspection is not a staging result",
            "real observation",
        ],
        "checklist honest staging evidence",
    );
    assert_all_markers(
        &section,
        &[
            "smtp server host/identifier",
            "staging url",
            "https://staging.cedric-lejeune.fr",
        ],
        "checklist SMTP-identifier versus staging-URL rule",
    );
    assert_any_marker(
        &section,
        &["allowed", "may appear", "intentionally documented"],
        "checklist intentionally allowed staging URL",
    );

    let (_, live_section) =
        heading_and_section(&checklist_text, |line| line.contains("live smtp test"));
    assert_all_markers(
        &live_section,
        &[
            "bookie_live_smtp=1",
            "bookie_live_smtp_host",
            "bookie_live_smtp_port",
            "bookie_live_smtp_from",
            "bookie_live_smtp_username",
            "bookie_live_smtp_password",
            "secure verification shell",
            "unset all six",
            "honest skip",
            "not run",
            "fail",
            "never pass",
            "smtp server host/identifier",
            "https://staging.cedric-lejeune.fr",
            "allowed",
        ],
        "checklist env-gated live SMTP interface",
    );
    assert_any_marker(
        &live_section,
        &[
            "deliberately absent",
            "gate absent",
            "gate-absent",
            "is absent",
        ],
        "checklist absent live gate",
    );
    assert_any_marker(
        &live_section,
        &["only when absent", "only an absent port", "only an absent"],
        "checklist port default only when absent",
    );
    assert!(
        !normalize(&live_section).contains("bookie__smtp__"),
        "the live checklist must not use legacy runtime SMTP variables"
    );
}

#[test]
fn live_smtp_test_uses_only_dedicated_env_and_docs_use_placeholders() {
    let source = live_smtp_source();
    let names = live_env_names(&source).unwrap_or_else(|error| panic!("{error}"));
    for required in [
        "BOOKIE_LIVE_SMTP",
        "BOOKIE_LIVE_SMTP_HOST",
        "BOOKIE_LIVE_SMTP_PORT",
        "BOOKIE_LIVE_SMTP_FROM",
        "BOOKIE_LIVE_SMTP_USERNAME",
        "BOOKIE_LIVE_SMTP_PASSWORD",
    ] {
        assert!(
            names.iter().any(|name| name == required),
            "tests/smtp_live.rs must read required live variable {required}; found {names:?}"
        );
    }
    for name in &names {
        assert!(
            name == "BOOKIE_LIVE_SMTP" || name.starts_with("BOOKIE_LIVE_SMTP_"),
            "tests/smtp_live.rs reads non-live environment variable {name}"
        );
    }
    assert!(
        !source.contains("BOOKIE__SMTP__"),
        "tests/smtp_live.rs must not read or recommend legacy BOOKIE__SMTP__* variables"
    );
    assert!(
        !source.contains("#[ignore]"),
        "the live SMTP gate must remain an honest runtime skip, not an ignored test"
    );

    let gate = function_source(&source, "fn live_gate_enabled()");
    assert_all_markers(
        gate,
        &[
            "err(varerror::notpresent) => false",
            "ok(value) if value == \"1\" => true",
            "ok(_) => panic!",
            "err(varerror::notunicode(_))",
            "panic!(\"live smtp test:",
        ],
        "live gate absent/invalid implementation",
    );

    let required = function_source(&source, "fn required_var(name: &'static str) -> String");
    assert_all_markers(
        required,
        &[
            "std::env::var(name)",
            "ok(value) if !value.trim().is_empty() => value",
            "err(varerror::notpresent)",
            "err(varerror::notunicode(_))",
            "panic!(\"live smtp test:",
        ],
        "required_var incomplete/non-Unicode implementation",
    );

    let invalid_port = function_source(&source, "fn invalid_port() -> !");
    assert_all_markers(
        invalid_port,
        &["-> !", "panic!(\"live smtp test: bookie_live_smtp_port"],
        "static sanitized invalid-port panic",
    );
    let port = function_source(&source, "fn live_port() -> u16");
    assert_all_markers(
        port,
        &[
            "err(varerror::notpresent) => return 587",
            "err(varerror::notunicode(_)) => invalid_port()",
            "value.trim().is_empty()",
            "value.parse::<u16>()",
            "ok(port) if port != 0 => port",
            "_ => invalid_port()",
        ],
        "live_port absent-only default and invalid-value implementation",
    );

    let live_test = function_source(&source, "async fn live_smtp_sends_one_message_when_gated()");
    assert_all_markers(
        live_test,
        &[
            "if !live_gate_enabled()",
            "eprintln!(\"live smtp test skipped: env gate absent\")",
            "return;",
            "required_var(\"bookie_live_smtp_host\")",
            "required_var(\"bookie_live_smtp_from\")",
            "required_var(\"bookie_live_smtp_username\")",
            "required_var(\"bookie_live_smtp_password\")",
            "let port = live_port();",
        ],
        "absent-gate skip and gate=1 required-variable implementation",
    );

    let normalized_source = normalize(&source);
    let panic_templates: Vec<&str> = normalized_source.split("panic!").skip(1).collect();
    assert!(
        panic_templates.len() >= 5,
        "gate, required variables and port failures must panic instead of passing trivially"
    );
    for template in panic_templates {
        assert!(
            template.starts_with("(\"live smtp test:"),
            "live failures must use static sanitized panic templates: {template}"
        );
        let end = template.find(')').unwrap_or(template.len());
        let template = &template[..end];
        for submitted_value in [
            "{value}",
            "{port}",
            "{password}",
            "{host}",
            "{from}",
            "{username}",
        ] {
            assert!(
                !template.contains(submitted_value),
                "live panic output must not disclose submitted values: {template}"
            );
        }
    }

    let deploy = deploy_doc();
    let (_, live_doc) = heading_and_section(&deploy, |line| line.contains("env-gated live test"));
    assert_all_markers(
        &live_doc,
        &[
            "approved staging",
            "separate deployment approval",
            "verification time",
            "bookie_live_smtp=1",
            "bookie_live_smtp_host",
            "bookie_live_smtp_port",
            "bookie_live_smtp_from",
            "bookie_live_smtp_username",
            "bookie_live_smtp_password",
            "587",
            "honest skip",
            "fail",
            "never pass",
            "not run",
            "smtp server host/identifier",
            "staging url",
            "https://staging.cedric-lejeune.fr",
        ],
        "docs/DEPLOY.md §8.8 live-test contract",
    );
    assert_any_marker(
        &live_doc,
        &["only when absent", "only an absent port", "only an absent"],
        "docs/DEPLOY.md port default only when absent",
    );
    assert_any_marker(
        &live_doc,
        &["sanitized test failure", "sanitized failure"],
        "docs/DEPLOY.md incomplete/invalid gate failure",
    );
    assert_any_marker(
        &live_doc,
        &[
            "failure output may name the affected variable",
            "failure output may name the variable",
        ],
        "docs/DEPLOY.md failure may name only the variable",
    );
    assert_any_marker(
        &live_doc,
        &[
            "must never display its submitted value",
            "must not display its value",
            "no value is logged",
        ],
        "docs/DEPLOY.md failure values stay undisclosed",
    );
    assert_any_marker(
        &live_doc,
        &["may appear", "allowed", "intentionally documented"],
        "docs/DEPLOY.md staging URL allowed in evidence",
    );
    assert!(
        !normalize(&live_doc).contains("bookie__smtp__"),
        "the live-test deployment command must not use legacy runtime variables"
    );

    for variable in [
        "BOOKIE_LIVE_SMTP_HOST",
        "BOOKIE_LIVE_SMTP_PORT",
        "BOOKIE_LIVE_SMTP_FROM",
        "BOOKIE_LIVE_SMTP_USERNAME",
        "BOOKIE_LIVE_SMTP_PASSWORD",
    ] {
        let export_marker = normalize(&format!("export {variable}="));
        let assignment = live_doc
            .lines()
            .find(|line| normalize(line).contains(&export_marker));
        let assignment = assignment.unwrap_or_else(|| {
            panic!("docs/DEPLOY.md live-test template must show an export for {variable}")
        });
        assert!(
            assignment.contains('<') && assignment.contains('>'),
            "docs/DEPLOY.md must keep {variable} as a placeholder, not a real value: {assignment}"
        );
    }
}
