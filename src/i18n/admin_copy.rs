//! Per-locale copy for the ADMIN shell, navigation menu, login page,
//! branding page, email templates page, dashboard page, SMTP page, event types
//! page, availability page, calendars page, bookings list page,
//! booking cancel confirmation page and availability troubleshooter page
//! (`/admin/login`, `/admin/branding`, `/admin/templates`, `/admin`,
//! `/admin/smtp`, `/admin/event_types`, `/admin/availability`, `/admin/calendars`,
//! `/admin/bookings`, `/admin/bookings/{id}/cancel`, `/admin/troubleshoot`
//! and the shared `admin/base.html` chrome rendered on every authenticated
//! admin page).
//!
//! Design rules (pinned by tests), mirroring `copy.rs` for the public flow:
//! - Every string here is APPLICATION chrome. Host-entered content — event
//!   titles/descriptions, attendee names, branding site name, calendar
//!   URLs/usernames, email template bodies — is NEVER in this table and
//!   passes through untranslated by design.
//! - No blind HTML translation: templates render these fields through
//!   Askama's auto-escaping (`{{ t.field }}`); this module never touches
//!   rendered HTML.
//! - Pre-existing English table entries are byte-identical to the pre-i18n
//!   hardcoded copy (unit-tested below), so existing English renders stay
//!   unchanged; the SMTP entries are new in phase 8.
//! - Scope so far: the shell (skip link, brand subtitle, logout, menu
//!   toggle, nav aria-label, footer), the nine navigation labels, the
//!   login page, the branding page (`admin/branding.html`), the email
//!   templates page (`admin/templates.html`), the dashboard page
//!   (`admin/dashboard.html`), the SMTP page (`admin/smtp.html`), the event
//!   types page (`admin/event_types.html`), the availability page
//!   (`admin/availability.html`), the calendars page
//!   (`admin/calendars.html`), the bookings list page
//!   (`admin/bookings.html`), the booking cancel confirmation page
//!   (`admin/booking_cancel_confirm.html`) and the availability
//!   troubleshooter page (`admin/troubleshoot.html`). Page-specific
//!   content of the remaining admin views (headings, ledes, tables,
//!   their `{% block title %}` overrides) is deliberately NOT here
//!   yet — later lots extend this table.
//! - The bookings list page translates its fixed interface copy and the
//!   six handler-made calendar sync diagnostic messages; booking data
//!   (attendee names, statuses, the sync state CSS-class suffixes, IDs,
//!   timestamps), routes and form attributes are NOT in this table and
//!   pass through untranslated.
//! - The booking cancel confirmation page translates only its fixed
//!   interface copy: the booking ID, attendee name and local start are
//!   runtime data interleaved with the translated sentence fragments;
//!   routes, the CSRF field and form attributes are NOT in this table
//!   and pass through untranslated.
//! - The availability page translates its fixed interface copy and the
//!   six handler-made validation error messages of the weekly and
//!   override forms; the rule *values* (scope `global`/`event`, weekday
//!   names, HH:MM times), the option *values* and routes are NOT in
//!   this table and pass through untranslated. The per-row update
//!   button keeps its technical `scope`/`day` suffix literal; only the
//!   leading verb is copy.
//! - The branding page translates its fixed interface copy and the seven
//!   handler-made validation error messages of the logo upload, position
//!   and site-name forms; the dimension and character limits inside two
//!   of them are runtime constants interleaved as sentence fragments
//!   (like the cancel page). Host-entered values (site name, logo content
//!   type), routes and form attributes are NOT in this table and pass
//!   through untranslated.
//! - The calendars page translates its fixed interface copy and the single
//!   handler-made invalid-form error message shared by the add and edit
//!   forms; host-entered calendar URLs/usernames, routes and form
//!   attributes are NOT in this table and pass through untranslated. The
//!   per-connection edit heading translates only its leading verb; the
//!   `username` suffix stays literal.
//! - The SMTP page translates its fixed interface copy and the handler-made
//!   import/runtime statuses, sanitized validation/transport errors and
//!   notices. Host/port/sender/username values, the localized status strings,
//!   routes and form attributes pass through untranslated by the template.
//!   The view and template have no password or ciphertext field.
//! - The event types page translates its fixed interface copy and the
//!   five handler-made validation error messages of the create and edit
//!   forms; host-entered event type titles/slugs/descriptions, the
//!   video-mode option *values* and routes are NOT in this table and
//!   pass through untranslated. Brand option labels (Jitsi, kMeet) stay
//!   literal in the template in every locale.
//! - The templates page translates only its fixed interface copy: kind
//!   labels, stored/default bodies, placeholder tokens and handler-made
//!   warnings/errors are NOT in this table and pass through untranslated.
//! - The troubleshoot page translates its fixed interface copy AND the
//!   handler-made diagnostics: the four query-validation error messages,
//!   the four RuleReason explanations, the fully-booked/available outcome
//!   explanations and the sanitized provider/connectivity diagnostic
//!   lines. The reason *codes*, the `data-reason-code` attribute, the
//!   sanitized class/status values, connection/write-back IDs,
//!   failure/candidate counts, slot times, the echoed form values, routes
//!   and form attributes are NOT in this table and pass through
//!   untranslated. Messages that interleave runtime values use sentence
//!   fragments (like the cancel and branding pages); no raw provider
//!   detail is ever added, so the diagnostic keeps exactly the same
//!   sanitized information content in every locale.
//! - The admin shell injects no copy into inline JS (the only inline script
//!   is the language selector, which reads the cookie, never copy), so the
//!   quote-free constraint of `copy.rs` does not apply here.

use super::Locale;

/// Every shell/navigation/login/branding/templates/dashboard/SMTP/event-types/
/// availability/calendars/bookings/cancel/troubleshoot string of the admin
/// workspace, for one locale. All fields are plain text — no
/// `{placeholder}` markers: the admin chrome carries no runtime values.
pub struct AdminCopy {
    // admin/base.html — shell
    /// Default `{% block title %}` of the shell ("Bookie admin").
    pub shell_title: &'static str,
    pub skip_to_content: &'static str,
    /// Brand subtitle next to the Bookie wordmark ("Host workspace").
    pub brand_sub: &'static str,
    pub log_out: &'static str,
    /// Accessible name of both navigation landmarks.
    pub nav_aria: &'static str,
    /// Mobile disclosure toggle label.
    pub menu: &'static str,
    pub footer: &'static str,
    // admin/nav_links.html — the nine navigation labels, in nav order.
    pub nav_dashboard: &'static str,
    pub nav_event_types: &'static str,
    pub nav_availability: &'static str,
    pub nav_calendars: &'static str,
    pub nav_smtp: &'static str,
    pub nav_templates: &'static str,
    pub nav_branding: &'static str,
    pub nav_bookings: &'static str,
    pub nav_troubleshoot: &'static str,
    // admin/login.html
    pub login_title: &'static str,
    pub login_heading: &'static str,
    pub login_lede: &'static str,
    pub login_error: &'static str,
    pub login_username_label: &'static str,
    pub login_password_label: &'static str,
    pub login_submit: &'static str,
    // admin/branding.html — page-specific static copy plus the seven
    // handler-made validation error messages of the logo upload, position
    // and site-name forms (rendered through Askama's auto-escaping like
    // every other field). Host-entered values (site name, logo content
    // type), routes and form attributes are NOT here: they pass through
    // untranslated by design. Two error messages carry runtime constants
    // (the dimension and character limits), so they are sentence
    // fragments interleaved with the constant, mirroring the cancel-page
    // fragments.
    /// `{% block title %}` override ("Branding · Bookie admin").
    pub branding_title: &'static str,
    pub branding_heading: &'static str,
    pub branding_lede: &'static str,
    // Logo panel.
    pub branding_logo_heading: &'static str,
    /// `alt` text of the current-logo preview image.
    pub branding_logo_alt: &'static str,
    /// Empty state shown when no logo is uploaded.
    pub branding_no_logo: &'static str,
    pub branding_logo_label: &'static str,
    pub branding_logo_submit: &'static str,
    pub branding_delete_confirm: &'static str,
    pub branding_delete_submit: &'static str,
    // Site name panel.
    pub branding_name_heading: &'static str,
    pub branding_name_hint: &'static str,
    pub branding_name_label: &'static str,
    pub branding_name_submit: &'static str,
    // Banner position panel. The radio *values* (`left`/`right`) stay
    // untranslated; only their visible labels are copy.
    pub branding_position_heading: &'static str,
    pub branding_position_label: &'static str,
    pub branding_position_left: &'static str,
    pub branding_position_right: &'static str,
    pub branding_position_submit: &'static str,
    // Handler-made validation errors of the upload, position and
    // site-name forms.
    /// Upload form: no `logo` file field in the multipart body.
    pub branding_error_logo_missing: &'static str,
    /// Upload form: empty logo or logo over the 512 KiB bound.
    pub branding_error_logo_size: &'static str,
    /// Upload form: not a raster PNG/JPEG/WebP (SVG & co rejected).
    pub branding_error_unsupported: &'static str,
    /// Upload form: corrupt or truncated image file.
    pub branding_error_corrupt: &'static str,
    /// Upload form: dimensions over the limit — leading fragment; the
    /// `{MAX}x{MAX}` constant follows, then
    /// `branding_error_dimensions_suffix`.
    pub branding_error_dimensions_prefix: &'static str,
    /// Upload form: dimensions over the limit — trailing fragment.
    pub branding_error_dimensions_suffix: &'static str,
    /// Position form: value neither `left` nor `right`.
    pub branding_error_position: &'static str,
    /// Site-name form: over the character bound — leading fragment; the
    /// constant follows, then `branding_error_name_suffix`.
    pub branding_error_name_prefix: &'static str,
    /// Site-name form: over the character bound — trailing fragment.
    pub branding_error_name_suffix: &'static str,
    // admin/templates.html — page-specific static copy. Kind labels,
    // stored/default bodies, placeholder tokens and handler-generated
    // warnings/errors are NOT here: they pass through untranslated.
    /// `{% block title %}` override ("Email templates · Bookie admin").
    pub templates_title: &'static str,
    pub templates_heading: &'static str,
    pub templates_lede: &'static str,
    /// Alert shown when a stored override has invalid placeholders.
    pub templates_invalid: &'static str,
    /// Notice shown when the embedded default was loaded into the editor.
    pub templates_prefilled: &'static str,
    pub templates_body_label: &'static str,
    pub templates_save: &'static str,
    /// `<summary>` of the embedded-default disclosure.
    pub templates_default_summary: &'static str,
    pub templates_default_hint: &'static str,
    pub templates_default_label: &'static str,
    pub templates_use_default: &'static str,
    pub templates_delete_confirm: &'static str,
    pub templates_delete_submit: &'static str,
    // admin/dashboard.html — page-specific static copy. Link hrefs stay
    // untranslated; only the visible link text and descriptions are copy.
    /// `{% block title %}` override ("Host dashboard · Bookie").
    pub dashboard_title: &'static str,
    pub dashboard_heading: &'static str,
    pub dashboard_lede: &'static str,
    /// Accessible name of the page's contents navigation landmark.
    pub dashboard_nav_aria: &'static str,
    pub dashboard_event_types_link: &'static str,
    pub dashboard_event_types_desc: &'static str,
    pub dashboard_availability_link: &'static str,
    pub dashboard_availability_desc: &'static str,
    pub dashboard_calendars_link: &'static str,
    pub dashboard_calendars_desc: &'static str,
    pub dashboard_smtp_link: &'static str,
    pub dashboard_smtp_desc: &'static str,
    pub dashboard_templates_link: &'static str,
    pub dashboard_templates_desc: &'static str,
    pub dashboard_bookings_link: &'static str,
    pub dashboard_bookings_desc: &'static str,
    pub dashboard_troubleshoot_link: &'static str,
    pub dashboard_troubleshoot_desc: &'static str,
    // admin/smtp.html — fixed copy plus handler-localized statuses,
    // sanitized errors and notices. Host values, routes and form attributes
    // stay untranslated; no password or ciphertext field exists here.
    pub smtp_title: &'static str,
    pub smtp_heading: &'static str,
    pub smtp_lede: &'static str,
    pub smtp_status_heading: &'static str,
    pub smtp_status_import_label: &'static str,
    pub smtp_status_runtime_label: &'static str,
    pub smtp_status_updated_label: &'static str,
    pub smtp_empty: &'static str,
    pub smtp_form_heading: &'static str,
    pub smtp_connection_legend: &'static str,
    pub smtp_host_label: &'static str,
    pub smtp_port_label: &'static str,
    pub smtp_connection_hint: &'static str,
    pub smtp_sender_label: &'static str,
    pub smtp_sender_hint: &'static str,
    pub smtp_auth_legend: &'static str,
    pub smtp_username_label: &'static str,
    pub smtp_username_hint: &'static str,
    pub smtp_password_label: &'static str,
    pub smtp_password_hint: &'static str,
    pub smtp_password_stored: &'static str,
    pub smtp_password_not_stored: &'static str,
    pub smtp_allow_private_label: &'static str,
    pub smtp_allow_private_hint: &'static str,
    pub smtp_test_save_submit: &'static str,
    pub smtp_test_save_hint: &'static str,
    pub smtp_danger_heading: &'static str,
    pub smtp_danger_lede: &'static str,
    pub smtp_clear_auth_heading: &'static str,
    pub smtp_clear_auth_confirm: &'static str,
    pub smtp_clear_auth_submit: &'static str,
    pub smtp_clear_heading: &'static str,
    pub smtp_clear_confirm: &'static str,
    pub smtp_clear_submit: &'static str,
    pub smtp_status_import_not_run: &'static str,
    pub smtp_status_import_empty: &'static str,
    pub smtp_status_import_imported_unverified: &'static str,
    pub smtp_status_import_invalid: &'static str,
    pub smtp_status_import_key_error: &'static str,
    pub smtp_status_import_existing: &'static str,
    pub smtp_status_runtime_unconfigured: &'static str,
    pub smtp_status_runtime_unverified: &'static str,
    pub smtp_status_runtime_verified: &'static str,
    pub smtp_status_runtime_key_error: &'static str,
    pub smtp_status_runtime_invalid: &'static str,
    pub smtp_status_updated_never: &'static str,
    pub smtp_error_invalid_form: &'static str,
    pub smtp_error_empty_host: &'static str,
    pub smtp_error_invalid_port: &'static str,
    pub smtp_error_invalid_sender: &'static str,
    pub smtp_error_display_name_sender: &'static str,
    pub smtp_error_noncanonical_sender: &'static str,
    pub smtp_error_incomplete_auth: &'static str,
    pub smtp_error_empty_username: &'static str,
    pub smtp_error_empty_password: &'static str,
    pub smtp_error_password_required: &'static str,
    pub smtp_error_invalid_stored_settings: &'static str,
    pub smtp_error_key: &'static str,
    pub smtp_error_save: &'static str,
    pub smtp_error_confirmation: &'static str,
    pub smtp_error_not_configured: &'static str,
    pub smtp_error_rate_limited: &'static str,
    pub smtp_error_dns: &'static str,
    pub smtp_error_policy_private: &'static str,
    pub smtp_error_policy_blocked: &'static str,
    pub smtp_error_connect: &'static str,
    pub smtp_error_timeout: &'static str,
    pub smtp_error_start_tls: &'static str,
    pub smtp_error_server: &'static str,
    pub smtp_error_build: &'static str,
    pub smtp_error_outcome_unknown: &'static str,
    pub smtp_notice_test_save_success: &'static str,
    pub smtp_notice_clear_auth_success: &'static str,
    pub smtp_notice_clear_success: &'static str,
    // admin/event_types.html — page-specific static copy plus the five
    // handler-made validation error messages of the create and edit
    // forms (rendered through Askama's auto-escaping like every other
    // field). Host-entered event type titles/slugs/descriptions, the
    // video-mode option *values* and routes are NOT here: they pass
    // through untranslated. Brand option labels (Jitsi, kMeet) stay
    // literal in the template in every locale.
    /// `{% block title %}` override ("Event types · Bookie admin").
    pub event_types_title: &'static str,
    pub event_types_heading: &'static str,
    pub event_types_lede: &'static str,
    pub event_types_list_heading: &'static str,
    /// Empty state of the list panel.
    pub event_types_empty: &'static str,
    /// Duration unit suffix in the list meta ("30 min").
    pub event_types_min_unit: &'static str,
    pub event_types_new_heading: &'static str,
    /// `Basics` fieldset legend, shared by the new and edit forms.
    pub event_types_basics_legend: &'static str,
    pub event_types_slug_label: &'static str,
    pub event_types_title_label: &'static str,
    pub event_types_description_label: &'static str,
    /// `Scheduling rules` fieldset legend, shared by both forms.
    pub event_types_scheduling_legend: &'static str,
    pub event_types_duration_label: &'static str,
    pub event_types_increment_label: &'static str,
    pub event_types_buffer_before_label: &'static str,
    pub event_types_buffer_after_label: &'static str,
    pub event_types_notice_label: &'static str,
    pub event_types_window_label: &'static str,
    /// `Video` fieldset legend, shared by both forms.
    pub event_types_video_legend: &'static str,
    pub event_types_video_mode_label: &'static str,
    /// Visible label of the `none` video-mode option (value untranslated).
    pub event_types_video_none: &'static str,
    /// Visible label of the `custom` video-mode option (value untranslated).
    pub event_types_video_custom: &'static str,
    pub event_types_jitsi_host_label: &'static str,
    pub event_types_video_template_label: &'static str,
    pub event_types_create_submit: &'static str,
    pub event_types_edit_heading: &'static str,
    pub event_types_save_submit: &'static str,
    // Handler-made validation errors of the create and edit forms. The
    // handler identifies each error kind with an internal code enum and
    // maps it to one of these fields — error kinds are never identified
    // by comparing translated strings.
    /// Both forms: invalid slug, blank title or non-positive
    /// duration/slot increment.
    pub event_types_error_required: &'static str,
    /// Both forms: a rule field is not a whole number.
    pub event_types_error_rule_numbers: &'static str,
    /// Both forms: a rule field is negative.
    pub event_types_error_rule_nonnegative: &'static str,
    /// Both forms: video mode outside 'jitsi'/'custom'/'kmeet'/'none'.
    pub event_types_error_video_mode: &'static str,
    /// Both forms: the slug is already taken by another event type.
    pub event_types_error_slug_taken: &'static str,
    // admin/availability.html — page-specific static copy plus the
    // handler-made validation error messages of the weekly-save and
    // date-block forms (rendered through Askama's auto-escaping like every
    // other field). The rule *values* (scope `global`/`event`, weekday
    // names, HH:MM times, ISO dates), the option *values*, the checkbox
    // field names and the routes are NOT here: they pass through
    // untranslated. Each scope renders its own pre-checked week form
    // (REQ-A1, no-JS admin workspace).
    /// `{% block title %}` override ("Availability · Bookie admin").
    pub availability_title: &'static str,
    pub availability_heading: &'static str,
    pub availability_lede: &'static str,
    pub availability_weekly_heading: &'static str,
    /// `Start`/`End` field labels of the weekly forms.
    pub availability_start_label: &'static str,
    pub availability_end_label: &'static str,
    /// Legend of the seven day checkboxes of each weekly form.
    pub availability_days_label: &'static str,
    /// Explains the replace-the-week semantics of a weekly save.
    pub availability_weekly_hint: &'static str,
    pub availability_scope_label: &'static str,
    /// Visible labels of the scope options (values untranslated).
    pub availability_scope_global: &'static str,
    pub availability_scope_event: &'static str,
    pub availability_event_id_label: &'static str,
    pub availability_weekly_submit: &'static str,
    // « Non disponible » date-range blocks (REQ-A3).
    pub availability_blocks_heading: &'static str,
    pub availability_block_start_label: &'static str,
    pub availability_block_end_label: &'static str,
    pub availability_block_add_submit: &'static str,
    pub availability_blocks_list_heading: &'static str,
    /// Empty state of the block list.
    pub availability_blocks_empty: &'static str,
    pub availability_block_delete_confirm: &'static str,
    pub availability_block_delete_submit: &'static str,
    // Pre-migration-0013 exceptions without block_id (AVAIL-10, issue #2):
    // listed and deletable in the admin, still honored by the engine.
    pub availability_legacy_heading: &'static str,
    pub availability_legacy_empty: &'static str,
    pub availability_legacy_delete_confirm: &'static str,
    // Handler-made validation errors of the weekly-save and block forms.
    /// Weekly form: unparseable HH:MM start or end.
    pub availability_error_time_range: &'static str,
    /// Weekly form: start not strictly before end.
    pub availability_error_start_before_end: &'static str,
    /// Both forms: unknown scope or unknown/missing event type.
    pub availability_error_scope: &'static str,
    /// Block form: unparseable ISO date.
    pub availability_error_date_override: &'static str,
    /// Block form: end date before start date.
    pub availability_error_block_range: &'static str,
    // admin/calendars.html — page-specific static copy plus the single
    // handler-made invalid-form error message of the add and edit forms
    // (rendered through Askama's auto-escaping like every other field).
    // Host-entered calendar URLs/usernames, routes and form attributes
    // are NOT here: they pass through untranslated. The per-connection
    // edit heading translates only its leading verb; the
    // `{{ connection.username }}` suffix stays literal.
    /// `{% block title %}` override ("Calendar connections · Bookie admin").
    pub calendars_title: &'static str,
    pub calendars_heading: &'static str,
    pub calendars_lede: &'static str,
    pub calendars_list_heading: &'static str,
    /// Empty state of the connections list.
    pub calendars_empty: &'static str,
    /// Column headers of the connections table.
    pub calendars_th_url: &'static str,
    pub calendars_th_username: &'static str,
    pub calendars_th_enabled: &'static str,
    pub calendars_th_private: &'static str,
    pub calendars_add_heading: &'static str,
    /// Field labels shared by the add and the per-connection edit forms.
    pub calendars_url_label: &'static str,
    pub calendars_username_label: &'static str,
    pub calendars_password_label: &'static str,
    pub calendars_allow_private_label: &'static str,
    pub calendars_add_submit: &'static str,
    /// Leading verb of the per-connection edit heading; the
    /// `{{ connection.username }}` suffix that follows stays untranslated.
    pub calendars_edit_prefix: &'static str,
    pub calendars_password_hint: &'static str,
    pub calendars_save_submit: &'static str,
    pub calendars_delete_confirm: &'static str,
    pub calendars_delete_submit: &'static str,
    /// Handler-made validation error of the add and edit forms: invalid
    /// CalDAV URL / username / password combination, a private host
    /// without the explicit opt-in, or an edit whose blank password has
    /// no stored row to fall back to. No host-entered value is
    /// interleaved — the message is a single fixed sentence per locale.
    pub calendars_error_invalid_form: &'static str,
    // admin/bookings.html — page-specific static copy plus the six
    // handler-made calendar sync diagnostic messages (rendered through
    // Askama's auto-escaping like every other field). Booking data
    // (attendee names, statuses, the sync state CSS-class suffixes, IDs,
    // timestamps), routes and form attributes are NOT here: they pass
    // through untranslated.
    /// `{% block title %}` override ("Bookings · Bookie admin").
    pub bookings_title: &'static str,
    pub bookings_heading: &'static str,
    pub bookings_lede: &'static str,
    /// Empty state of the bookings table.
    pub bookings_empty: &'static str,
    /// Column headers of the bookings table.
    pub bookings_th_booking: &'static str,
    pub bookings_th_attendee: &'static str,
    pub bookings_th_start: &'static str,
    pub bookings_th_status: &'static str,
    pub bookings_th_sync: &'static str,
    pub bookings_th_actions: &'static str,
    /// Per-row cancel link label (shown for pending/confirmed rows).
    pub bookings_cancel_link: &'static str,
    // Handler-made calendar sync diagnostic messages of the bookings
    // list (rendered through Askama's auto-escaping like every other
    // field). The sync *state* CSS-class suffixes (`pending`, `failed`,
    // `written`, `done`, `unwritten`, `none`) stay untranslated; only
    // the human-readable message is copy. Booking data (attendee names,
    // statuses, IDs, timestamps) is NOT here: it passes through
    // untranslated.
    /// Outbox row in `pending`/`sending` status.
    pub bookings_sync_pending: &'static str,
    /// Outbox row in `dead` status.
    pub bookings_sync_failed: &'static str,
    /// Outbox row `done` with a `calendar_href` on the booking.
    pub bookings_sync_written: &'static str,
    /// Outbox row `done` without a `calendar_href`.
    pub bookings_sync_complete: &'static str,
    /// No outbox row and the booking is `confirmed`.
    pub bookings_sync_unwritten: &'static str,
    /// No outbox row and the booking is not `confirmed`.
    pub bookings_sync_none: &'static str,
    // admin/booking_cancel_confirm.html — page-specific static copy.
    /// Booking ID, attendee name and local start are runtime data and
    /// stay untranslated; only the fixed sentence fragments around them
    /// are copy. Routes, the CSRF field and form attributes are NOT here.
    /// `{% block title %}` override ("Cancel booking · Bookie admin").
    pub cancel_title: &'static str,
    pub cancel_heading: &'static str,
    pub cancel_lede: &'static str,
    /// Leading fragment of the summary heading; the `{{ booking_id }}`
    /// suffix that follows stays untranslated.
    pub cancel_summary_prefix: &'static str,
    /// Fixed sentence fragments of the confirmation question, interleaved
    /// with the untranslated `{{ booking_id }}`, `{{ attendee_name }}`
    /// and `{{ local_start }}` runtime values.
    pub cancel_question_prefix: &'static str,
    pub cancel_question_for: &'static str,
    pub cancel_question_at: &'static str,
    pub cancel_question_suffix: &'static str,
    pub cancel_meta: &'static str,
    pub cancel_submit: &'static str,
    pub cancel_back_link: &'static str,
    // admin/troubleshoot.html — page-specific static copy plus the
    // handler-made validation errors, rule-exclusion explanations,
    // outcome explanations and sanitized provider/connectivity
    // diagnostics (rendered through Askama's auto-escaping like every
    // other field). The reason *codes* (`blocked_day`, …), the
    // `data-reason-code` attribute, the sanitized class/status values,
    // connection/write-back IDs, failure/candidate counts, slot times,
    // the echoed form values, routes and form attributes are NOT here:
    // they pass through untranslated. No raw provider detail is ever
    // added — the diagnostic keeps exactly the same sanitized
    // information content in every locale.
    /// `{% block title %}` override ("Availability troubleshooter · Bookie").
    pub troubleshoot_title: &'static str,
    pub troubleshoot_heading: &'static str,
    pub troubleshoot_lede: &'static str,
    pub troubleshoot_form_heading: &'static str,
    pub troubleshoot_event_label: &'static str,
    pub troubleshoot_date_label: &'static str,
    pub troubleshoot_time_label: &'static str,
    pub troubleshoot_submit: &'static str,
    pub troubleshoot_result_heading: &'static str,
    pub troubleshoot_slots_heading: &'static str,
    pub troubleshoot_back_link: &'static str,
    // Handler-made validation errors of the troubleshoot query form.
    /// Unparseable or missing event type id.
    pub troubleshoot_error_event: &'static str,
    /// Unparseable date; the `YYYY-MM-DD` format code stays literal.
    pub troubleshoot_error_date: &'static str,
    /// Unparseable time; the `HH:MM`/`HH:MM:SS` format codes stay literal.
    pub troubleshoot_error_time: &'static str,
    /// No active event type row for the requested id.
    pub troubleshoot_error_not_found: &'static str,
    // Handler-made rule-exclusion explanations, one per RuleReason
    // variant. The reason *codes* stay untranslated.
    pub troubleshoot_reason_blocked_day: &'static str,
    pub troubleshoot_reason_outside_hours: &'static str,
    pub troubleshoot_reason_booking_window: &'static str,
    pub troubleshoot_reason_min_notice: &'static str,
    // Handler-made outcome explanations. The fully-booked message
    // carries the runtime candidate count between its two fragments.
    pub troubleshoot_fully_booked_prefix: &'static str,
    pub troubleshoot_fully_booked_suffix: &'static str,
    pub troubleshoot_available: &'static str,
    // Handler-made provider/connectivity diagnostics. The sanitized
    // class/status values, IDs and counts are runtime data interleaved
    // with these sentence fragments; pure punctuation that is identical
    // in every locale (the trailing ".", the " (" … ")." around the
    // failure count) stays literal in the handler.
    /// Leading fragment of the "Provider health: {class}." line, shared
    /// with the partial-failure line.
    pub troubleshoot_provider_health_prefix: &'static str,
    /// Trailing fragment of the "Provider health: {failed} …" line.
    pub troubleshoot_provider_partial_suffix: &'static str,
    /// Leading fragment of the "Provider error class: {class}." line.
    pub troubleshoot_provider_error_prefix: &'static str,
    /// Leading fragment of both "Connection {id} …" lines.
    pub troubleshoot_connection_prefix: &'static str,
    /// Between the connection id and the sanitized class (error variant).
    pub troubleshoot_connection_error_infix: &'static str,
    /// Between the connection id and the failure count (plain variant).
    pub troubleshoot_connection_plain_infix: &'static str,
    /// After the failure count, shared by both connection variants.
    pub troubleshoot_connection_failures: &'static str,
    /// Leading fragment of the "Write-back operation {id} …" line.
    pub troubleshoot_writeback_prefix: &'static str,
    /// Between the write-back id and the sanitized status value.
    pub troubleshoot_writeback_status_infix: &'static str,
    /// Leading fragment of the "Write-back error class: {class}." line.
    pub troubleshoot_writeback_error_prefix: &'static str,
    /// Fallback detail line when no persisted error row exists.
    pub troubleshoot_provider_no_detail: &'static str,
    /// Explanation of the calendar-unreachable diagnosis.
    pub troubleshoot_provider_explanation: &'static str,
    /// Corrective-path sentence appended after the detail lines.
    pub troubleshoot_provider_corrective: &'static str,
}

impl Locale {
    /// The admin shell/login/branding/templates/dashboard/SMTP/event-types/
    /// availability/calendars/bookings/cancel/troubleshoot copy table for
    /// this locale.
    pub fn admin_copy(self) -> &'static AdminCopy {
        match self {
            Locale::Fr => &FR,
            Locale::En => &EN,
            Locale::De => &DE,
            Locale::Es => &ES,
        }
    }
}

// ---------------------------------------------------------------------------
// English — byte-identical to the pre-i18n hardcoded copy (pinned by tests).
// ---------------------------------------------------------------------------

static EN: AdminCopy = AdminCopy {
    shell_title: "Bookie admin",
    skip_to_content: "Skip to content",
    brand_sub: "Host workspace",
    log_out: "Log out",
    nav_aria: "Host dashboard",
    menu: "Menu",
    footer: "Bookie admin · self-hosted scheduling workspace",
    nav_dashboard: "Dashboard",
    nav_event_types: "Event types",
    nav_availability: "Availability",
    nav_calendars: "Calendars",
    nav_smtp: "SMTP",
    nav_templates: "Email templates",
    nav_branding: "Branding",
    nav_bookings: "Bookings",
    nav_troubleshoot: "Troubleshooter",
    login_title: "Host login · Bookie",
    login_heading: "Host login",
    login_lede: "Sign in to manage event types, availability, calendars and bookings.",
    login_error: "Invalid username or password. Try again.",
    login_username_label: "Username",
    login_password_label: "Password",
    login_submit: "Sign in",
    branding_title: "Branding · Bookie admin",
    branding_heading: "Branding",
    branding_lede: "Upload a raster logo (PNG, JPEG or WebP, at most 512 KiB) and/or set an optional site name to show a banner at the top of the public booking page, and choose which side it sits on. SVG files are not accepted.",
    branding_logo_heading: "Logo",
    branding_logo_alt: "Current logo",
    branding_no_logo: "No logo uploaded — the public banner shows the site name alone (or nothing when no name is set either).",
    branding_logo_label: "Logo image (PNG, JPEG or WebP, max 512 KiB)",
    branding_logo_submit: "Upload logo",
    branding_delete_confirm: "Delete the current logo? The public banner disappears. This cannot be undone.",
    branding_delete_submit: "Yes, delete",
    branding_name_heading: "Site name",
    branding_name_hint: "Optional name shown in the public banner next to the logo — or alone when no logo is uploaded. At most 100 characters; leading and trailing spaces are removed. Leave empty to clear it. With neither a name nor a logo, the public page shows no banner.",
    branding_name_label: "Site name (optional, max 100 characters)",
    branding_name_submit: "Save site name",
    branding_position_heading: "Banner position",
    branding_position_label: "Position on the public page",
    branding_position_left: "Left",
    branding_position_right: "Right",
    branding_position_submit: "Save position",
    branding_error_logo_missing: "Choose a PNG, JPEG or WebP image to upload.",
    branding_error_logo_size: "The logo must be a non-empty image of at most 512 KiB.",
    branding_error_unsupported: "Unsupported image. Upload a raster PNG, JPEG or WebP file — SVG is not accepted.",
    branding_error_corrupt: "The image file is corrupt or truncated. Upload a valid PNG, JPEG or WebP image.",
    branding_error_dimensions_prefix: "The image dimensions exceed the ",
    branding_error_dimensions_suffix: " pixel limit.",
    branding_error_position: "Position must be left or right.",
    branding_error_name_prefix: "The site name must be at most ",
    branding_error_name_suffix: " characters.",
    templates_title: "Email templates · Bookie admin",
    templates_heading: "Email templates",
    templates_lede: "Override the emails Bookie sends. Allowed placeholders come only from the email context. Visitor notes and additional attendee emails are never available. Each section shows the embedded default: load it into the editor to reuse it, or delete a customization to restore it. Nothing is overwritten until you save.",
    templates_invalid: "This template has invalid placeholders. The default template will be used until it's fixed.",
    templates_prefilled: "Default loaded into the editor. Nothing is saved until you click Save template — your stored customization stays untouched until then.",
    templates_body_label: "HTML override",
    templates_save: "Save template",
    templates_default_summary: "Embedded default template",
    templates_default_hint: "This is what Bookie sends when no override is saved for this kind. It uses only the allowed placeholders, so it can be saved as-is.",
    templates_default_label: "Default source (read-only)",
    templates_use_default: "Load default into editor",
    templates_delete_confirm: "Delete this custom template? The embedded default will be used. This cannot be undone.",
    templates_delete_submit: "Yes, delete",
    dashboard_title: "Host dashboard · Bookie",
    dashboard_heading: "Host dashboard",
    dashboard_lede: "Everything that shapes what visitors can book, in one workspace.",
    dashboard_nav_aria: "Workspace sections",
    dashboard_event_types_link: "Event types",
    dashboard_event_types_desc: "What visitors can book: duration, slot increment, buffers, notice and video link.",
    dashboard_availability_link: "Availability",
    dashboard_availability_desc: "Weekly hours and one-off date overrides that gate every offered slot.",
    dashboard_calendars_link: "Calendars",
    dashboard_calendars_desc: "The CalDAV connections Bookie reads busy time from and writes bookings to.",
    dashboard_smtp_link: "SMTP delivery",
    dashboard_smtp_desc: "The outgoing mail account, delivery verification and credential removal.",
    dashboard_templates_link: "Email templates",
    dashboard_templates_desc: "Confirmation, reminder and cancellation emails sent to visitors.",
    dashboard_bookings_link: "Bookings",
    dashboard_bookings_desc: "Every booking with its status and calendar sync state.",
    dashboard_troubleshoot_link: "Availability troubleshooter",
    dashboard_troubleshoot_desc: "Read-only check that explains why a slot is offered or withheld.",
    smtp_title: "SMTP settings · Bookie admin",
    smtp_heading: "SMTP delivery",
    smtp_lede: "Configure the single outgoing account used for booking emails. STARTTLS is required; the password is write-only and is never rendered back.",
    smtp_status_heading: "Configuration status",
    smtp_status_import_label: "Legacy import",
    smtp_status_runtime_label: "Delivery",
    smtp_status_updated_label: "Last updated",
    smtp_empty: "No SMTP account is configured. Booking emails remain pending until you test and save a valid account.",
    smtp_form_heading: "Outgoing account",
    smtp_connection_legend: "Server",
    smtp_host_label: "SMTP host",
    smtp_port_label: "Port",
    smtp_connection_hint: "Use STARTTLS on port 587 where supported. Implicit TLS on port 465 and plaintext SMTP are not supported.",
    smtp_sender_label: "From address",
    smtp_sender_hint: "Canonical email address only, without a display name or angle brackets. The test message is addressed to this same address.",
    smtp_auth_legend: "Authentication (optional)",
    smtp_username_label: "Username",
    smtp_username_hint: "Leave the username and password blank to use a relay without authentication.",
    smtp_password_label: "Password",
    smtp_password_hint: "Always enter a new password here; it is never prefilled. Leave blank to preserve the stored password when a username is present.",
    smtp_password_stored: "A password is stored. Its value is never displayed.",
    smtp_password_not_stored: "No password is stored.",
    smtp_allow_private_label: "Allow approved private networks",
    smtp_allow_private_hint: "Opt in only for RFC1918, loopback, IPv6 ULA and CGNAT/Tailscale ranges. Link-local, cloud metadata, multicast, reserved and other unvalidated addresses remain blocked.",
    smtp_test_save_submit: "Test and save",
    smtp_test_save_hint: "This sends a real test email to the From address. The candidate replaces the active account only after the test succeeds; on failure, the previous account stays active.",
    smtp_danger_heading: "Dangerous actions",
    smtp_danger_lede: "These actions send no email and do not require the old encryption key. Delivery must be verified again before booking emails can resume.",
    smtp_clear_auth_heading: "Remove authentication",
    smtp_clear_auth_confirm: "Remove the username and password? Host, port, From address and network permission are kept, but the account becomes unverified and booking emails remain pending.",
    smtp_clear_auth_submit: "Yes, remove authentication",
    smtp_clear_heading: "Delete the SMTP configuration",
    smtp_clear_confirm: "Delete the entire SMTP account? Booking emails remain pending. The legacy import marker is preserved, so old TOML/env values are not imported again.",
    smtp_clear_submit: "Yes, delete SMTP configuration",
    smtp_status_import_not_run: "No legacy import result is recorded.",
    smtp_status_import_empty: "No legacy settings were present; the empty import was recorded.",
    smtp_status_import_imported_unverified: "Imported once without sending a test. Delivery is unverified and booking emails remain pending.",
    smtp_status_import_invalid: "The legacy settings are incomplete or invalid. No legacy configuration was activated; enter and test a valid account here.",
    smtp_status_import_key_error: "The legacy password could not be protected because the SMTP key is missing or invalid. No legacy configuration was activated.",
    smtp_status_import_existing: "Existing dashboard settings were preserved; legacy values were not imported.",
    smtp_status_runtime_unconfigured: "Not configured; booking emails remain pending.",
    smtp_status_runtime_unverified: "Configuration present but not verified; booking emails remain pending until a successful test.",
    smtp_status_runtime_verified: "The latest admin test succeeded. Later delivery failures follow the normal retry policy.",
    smtp_status_runtime_key_error: "The stored password cannot be decrypted with the current SMTP key. Booking emails remain pending; replace the password or clear the configuration.",
    smtp_status_runtime_invalid: "The stored configuration is invalid. Booking emails remain pending; test and save a valid account.",
    smtp_status_updated_never: "No saved configuration",
    smtp_error_invalid_form: "Check the required fields and submit the form again.",
    smtp_error_empty_host: "Enter an SMTP host.",
    smtp_error_invalid_port: "Enter a port between 1 and 65535.",
    smtp_error_invalid_sender: "Enter a valid From email address.",
    smtp_error_display_name_sender: "Use only the email address in From; display names are not allowed.",
    smtp_error_noncanonical_sender: "Use the canonical From address without angle brackets, comments, or surrounding whitespace.",
    smtp_error_incomplete_auth: "Supply both username and password, or leave both blank for a relay without authentication.",
    smtp_error_empty_username: "Enter a username when authentication is used.",
    smtp_error_empty_password: "Enter a password when authentication is used.",
    smtp_error_password_required: "A blank password can preserve only an existing secret. Enter a password, or leave the username blank for a relay without authentication.",
    smtp_error_invalid_stored_settings: "The stored SMTP configuration is invalid. Enter and test a valid replacement, or clear it.",
    smtp_error_key: "The SMTP key is missing or invalid, or the stored password cannot be decrypted. No secret was displayed; you can still clear the configuration.",
    smtp_error_save: "The SMTP change could not be saved. Reload this page to see the current state before retrying.",
    smtp_error_confirmation: "Confirm the destructive action before submitting again.",
    smtp_error_not_configured: "SMTP is not configured; there is nothing to clear.",
    smtp_error_rate_limited: "Too many SMTP tests were requested. Wait before retrying; this request sent no test.",
    smtp_error_dns: "The SMTP host could not be resolved. The previous account is still active.",
    smtp_error_policy_private: "The SMTP host uses a private address. Explicitly allow approved private networks or choose a public host. The previous account is still active.",
    smtp_error_policy_blocked: "The SMTP host resolved to a forbidden or unvalidated address. The previous account is still active.",
    smtp_error_connect: "Bookie could not connect to the SMTP server. The previous account is still active.",
    smtp_error_timeout: "The SMTP test exceeded its deadline. The previous account is still active; check the sender mailbox before retrying because the outcome may be uncertain.",
    smtp_error_start_tls: "STARTTLS negotiation or certificate validation failed. The previous account is still active.",
    smtp_error_server: "The SMTP server rejected the test message or its credentials. No server response is exposed; the previous account is still active.",
    smtp_error_build: "The test message could not be built. The previous account is still active.",
    smtp_error_outcome_unknown: "The test outcome is unknown and the message may have been accepted. The previous account is still active; check the sender mailbox before retrying.",
    smtp_notice_test_save_success: "The test email was accepted and the tested SMTP account is now active.",
    smtp_notice_clear_auth_success: "Authentication was removed. The connection settings were kept, delivery is unverified, and booking emails remain pending.",
    smtp_notice_clear_success: "The SMTP configuration was deleted. Booking emails remain pending and legacy values will not be reimported.",
    event_types_title: "Event types · Bookie admin",
    event_types_heading: "Event types",
    event_types_lede: "Event types define what visitors can book and the rules each booking follows.",
    event_types_list_heading: "Current event types",
    event_types_empty: "No event types yet. Create one below.",
    event_types_min_unit: "min",
    event_types_new_heading: "New event type",
    event_types_basics_legend: "Basics",
    event_types_slug_label: "Slug",
    event_types_title_label: "Title",
    event_types_description_label: "Description",
    event_types_scheduling_legend: "Scheduling rules",
    event_types_duration_label: "Duration (minutes)",
    event_types_increment_label: "Slot increment (minutes)",
    event_types_buffer_before_label: "Buffer before (minutes)",
    event_types_buffer_after_label: "Buffer after (minutes)",
    event_types_notice_label: "Minimum notice (minutes)",
    event_types_window_label: "Booking window (days)",
    event_types_video_legend: "Video",
    event_types_video_mode_label: "Video mode",
    event_types_video_none: "None",
    event_types_video_custom: "Custom URL",
    event_types_jitsi_host_label: "Jitsi host",
    event_types_video_template_label: "Video URL template",
    event_types_create_submit: "Create event type",
    event_types_edit_heading: "Edit event types",
    event_types_save_submit: "Save event type",
    event_types_error_required: "Invalid event type: a valid slug, title, duration and slot increment are required.",
    event_types_error_rule_numbers: "Invalid event type: rule fields must be whole numbers.",
    event_types_error_rule_nonnegative: "Invalid event type: rule fields must be zero or greater.",
    event_types_error_video_mode: "Invalid event type: video mode must be 'jitsi', 'custom', 'kmeet' or 'none'.",
    event_types_error_slug_taken: "That slug is already taken.",
    availability_title: "Availability · Bookie admin",
    availability_heading: "Availability",
    availability_lede: "Weekly hours and date overrides decide which slots the booking page can offer.",
    availability_weekly_heading: "Weekly hours",
    availability_start_label: "Start",
    availability_end_label: "End",
    availability_days_label: "Days",
    availability_weekly_hint: "Each checked day keeps its own hours; unchecked days are removed for this scope.",
    availability_scope_label: "Scope",
    availability_scope_global: "Global",
    availability_scope_event: "Event",
    availability_event_id_label: "Event type ID",
    availability_weekly_submit: "Save weekly hours",
    availability_blocks_heading: "Unavailable",
    availability_block_start_label: "First date",
    availability_block_end_label: "Last date",
    availability_block_add_submit: "Add block",
    availability_blocks_list_heading: "Existing blocks",
    availability_blocks_empty: "No unavailable blocks yet.",
    availability_block_delete_confirm: "Delete this unavailable block? Every covered day becomes bookable again.",
    availability_block_delete_submit: "Yes, delete",
    availability_legacy_heading: "Existing exceptions",
    availability_legacy_empty: "No earlier exceptions.",
    availability_legacy_delete_confirm: "Delete this exception? The date falls back to the weekly hours.",
    availability_error_time_range: "Invalid time range.",
    availability_error_start_before_end: "Start must be before end.",
    availability_error_scope: "Invalid availability scope.",
    availability_error_date_override: "Invalid date override.",
    availability_error_block_range: "End date must not be before start date.",
    calendars_title: "Calendar connections · Bookie admin",
    calendars_heading: "Calendar connections",
    calendars_lede: "CalDAV accounts Bookie reads busy time from and writes bookings to. Credentials are write-only and never rendered back.",
    calendars_list_heading: "Connected calendars",
    calendars_empty: "No calendars connected",
    calendars_th_url: "URL",
    calendars_th_username: "Username",
    calendars_th_enabled: "Enabled",
    calendars_th_private: "Private hosts",
    calendars_add_heading: "Add calendar",
    calendars_url_label: "CalDAV URL",
    calendars_username_label: "Username",
    calendars_password_label: "Password",
    calendars_allow_private_label: "Allow private hosts",
    calendars_add_submit: "Add calendar",
    calendars_edit_prefix: "Edit",
    calendars_password_hint: "Leave blank to keep the current password.",
    calendars_save_submit: "Save calendar",
    calendars_delete_confirm: "Delete this calendar? Past bookings will keep their original calendar reference.",
    calendars_delete_submit: "Yes, delete",
    calendars_error_invalid_form: "Enter a valid CalDAV URL, username, and password. Private hosts require explicit permission.",
    bookings_title: "Bookings · Bookie admin",
    bookings_heading: "Bookings",
    bookings_lede: "Every booking with its status and calendar sync state, newest first.",
    bookings_empty: "No bookings yet.",
    bookings_th_booking: "Booking",
    bookings_th_attendee: "Attendee",
    bookings_th_start: "Start",
    bookings_th_status: "Status",
    bookings_th_sync: "Calendar sync",
    bookings_th_actions: "Actions",
    bookings_cancel_link: "Cancel booking",
    bookings_sync_pending: "Calendar sync pending",
    bookings_sync_failed: "Calendar sync failed",
    bookings_sync_written: "Calendar event written",
    bookings_sync_complete: "Calendar sync complete",
    bookings_sync_unwritten: "No calendar write-back configured",
    bookings_sync_none: "No calendar operation",
    cancel_title: "Cancel booking · Bookie admin",
    cancel_heading: "Cancel booking",
    cancel_lede: "Confirm the cancellation below. This notifies the attendee and queues calendar cleanup.",
    cancel_summary_prefix: "Booking #",
    cancel_question_prefix: "Cancel booking #",
    cancel_question_for: " for ",
    cancel_question_at: " at ",
    cancel_question_suffix: "?",
    cancel_meta: "The booking history will remain available. Calendar cleanup and notifications will be queued.",
    cancel_submit: "Cancel booking",
    cancel_back_link: "Back to bookings",
    troubleshoot_title: "Availability troubleshooter · Bookie",
    troubleshoot_heading: "Availability troubleshooter",
    troubleshoot_lede: "Read-only check using the same availability engine as the booking page.",
    troubleshoot_form_heading: "Check a slot",
    troubleshoot_event_label: "Event type",
    troubleshoot_date_label: "Date",
    troubleshoot_time_label: "Time (optional)",
    troubleshoot_submit: "Check availability",
    troubleshoot_result_heading: "Result",
    troubleshoot_slots_heading: "Open slots",
    troubleshoot_back_link: "Back to dashboard",
    troubleshoot_error_event: "Invalid or missing event type. Choose an active event type.",
    troubleshoot_error_date: "Invalid date. Use YYYY-MM-DD.",
    troubleshoot_error_time: "Invalid time. Use HH:MM or HH:MM:SS.",
    troubleshoot_error_not_found: "Event type not found. Choose an active event type.",
    troubleshoot_reason_blocked_day: "A blocked date override closes this day.",
    troubleshoot_reason_outside_hours: "No weekly rule, valid override, or slot grid opening covers this date/time.",
    troubleshoot_reason_booking_window: "This date is beyond the event type's advance-booking window.",
    troubleshoot_reason_min_notice: "This slot is inside the event type's minimum-notice horizon.",
    troubleshoot_fully_booked_prefix: "All ",
    troubleshoot_fully_booked_suffix: " candidate slot(s) are taken or overlap a buffer/calendar busy interval.",
    troubleshoot_available: "The availability engine reports open slot(s) for this request.",
    troubleshoot_provider_health_prefix: "Provider health: ",
    troubleshoot_provider_partial_suffix: " calendar read(s) failed.",
    troubleshoot_provider_error_prefix: "Provider error class: ",
    troubleshoot_connection_prefix: "Connection ",
    troubleshoot_connection_error_infix: ": persisted provider error ",
    troubleshoot_connection_plain_infix: ": ",
    troubleshoot_connection_failures: " consecutive failure(s)",
    troubleshoot_writeback_prefix: "Write-back operation ",
    troubleshoot_writeback_status_infix: ": status ",
    troubleshoot_writeback_error_prefix: "Write-back error class: ",
    troubleshoot_provider_no_detail: "The provider reported a failure; no persisted connection/write-back error was available.",
    troubleshoot_provider_explanation: "Calendar busy read failed. This is a provider/connectivity diagnostic, not a rule exclusion.",
    troubleshoot_provider_corrective: "Corrective path: check the enabled CalDAV connection, credentials, and network, then retry the busy read.",
};

// ---------------------------------------------------------------------------
// Français
// ---------------------------------------------------------------------------

static FR: AdminCopy = AdminCopy {
    shell_title: "Admin Bookie",
    skip_to_content: "Aller au contenu",
    brand_sub: "Espace hôte",
    log_out: "Se déconnecter",
    nav_aria: "Tableau de bord hôte",
    menu: "Menu",
    footer: "Admin Bookie · espace de planification auto-hébergé",
    nav_dashboard: "Tableau de bord",
    nav_event_types: "Types d'événement",
    nav_availability: "Disponibilités",
    nav_calendars: "Calendriers",
    nav_smtp: "SMTP",
    nav_templates: "Modèles d'e-mail",
    nav_branding: "Image de marque",
    nav_bookings: "Réservations",
    nav_troubleshoot: "Diagnostic",
    login_title: "Connexion hôte · Bookie",
    login_heading: "Connexion hôte",
    login_lede: "Connectez-vous pour gérer les types d'événement, les disponibilités, les calendriers et les réservations.",
    login_error: "Identifiant ou mot de passe invalide. Réessayez.",
    login_username_label: "Nom d'utilisateur",
    login_password_label: "Mot de passe",
    login_submit: "Se connecter",
    branding_title: "Image de marque · Admin Bookie",
    branding_heading: "Image de marque",
    branding_lede: "Téléversez un logo matriciel (PNG, JPEG ou WebP, 512 Kio maximum) et/ou définissez un nom de site facultatif pour afficher une bannière en haut de la page publique de réservation, et choisissez de quel côté elle apparaît. Les fichiers SVG ne sont pas acceptés.",
    branding_logo_heading: "Logo",
    branding_logo_alt: "Logo actuel",
    branding_no_logo: "Aucun logo téléversé — la bannière publique affiche le nom du site seul (ou rien si aucun nom n'est défini non plus).",
    branding_logo_label: "Image du logo (PNG, JPEG ou WebP, 512 Kio max)",
    branding_logo_submit: "Téléverser le logo",
    branding_delete_confirm: "Supprimer le logo actuel ? La bannière publique disparaît. Cette action est irréversible.",
    branding_delete_submit: "Oui, supprimer",
    branding_name_heading: "Nom du site",
    branding_name_hint: "Nom facultatif affiché dans la bannière publique à côté du logo — ou seul lorsqu'aucun logo n'est téléversé. 100 caractères maximum ; les espaces en début et en fin sont supprimés. Laissez vide pour l'effacer. Sans nom ni logo, la page publique n'affiche aucune bannière.",
    branding_name_label: "Nom du site (facultatif, 100 caractères max)",
    branding_name_submit: "Enregistrer le nom du site",
    branding_position_heading: "Position de la bannière",
    branding_position_label: "Position sur la page publique",
    branding_position_left: "Gauche",
    branding_position_right: "Droite",
    branding_position_submit: "Enregistrer la position",
    branding_error_logo_missing: "Choisissez une image PNG, JPEG ou WebP à téléverser.",
    branding_error_logo_size: "Le logo doit être une image non vide de 512 Kio maximum.",
    branding_error_unsupported: "Image non prise en charge. Téléversez un fichier matriciel PNG, JPEG ou WebP — le SVG n'est pas accepté.",
    branding_error_corrupt: "Le fichier image est corrompu ou tronqué. Téléversez une image PNG, JPEG ou WebP valide.",
    branding_error_dimensions_prefix: "Les dimensions de l'image dépassent la limite de ",
    branding_error_dimensions_suffix: " pixels.",
    branding_error_position: "La position doit être gauche ou droite.",
    branding_error_name_prefix: "Le nom du site doit comporter au maximum ",
    branding_error_name_suffix: " caractères.",
    templates_title: "Modèles d'e-mail · Admin Bookie",
    templates_heading: "Modèles d'e-mail",
    templates_lede: "Personnalisez les e-mails envoyés par Bookie. Les variables autorisées proviennent uniquement du contexte de l'e-mail. Les notes des visiteurs et les adresses e-mail supplémentaires des participants ne sont jamais disponibles. Chaque section affiche la valeur par défaut intégrée : chargez-la dans l'éditeur pour la réutiliser, ou supprimez une personnalisation pour la restaurer. Rien n'est écrasé tant que vous n'enregistrez pas.",
    templates_invalid: "Ce modèle contient des variables invalides. Le modèle par défaut sera utilisé tant qu'il n'est pas corrigé.",
    templates_prefilled: "Valeur par défaut chargée dans l'éditeur. Rien n'est enregistré tant que vous n'avez pas cliqué sur Enregistrer le modèle — votre personnalisation stockée reste intacte jusqu'alors.",
    templates_body_label: "Remplacement HTML",
    templates_save: "Enregistrer le modèle",
    templates_default_summary: "Modèle par défaut intégré",
    templates_default_hint: "C'est ce que Bookie envoie lorsqu'aucun remplacement n'est enregistré pour ce type. Il n'utilise que les variables autorisées ; il peut donc être enregistré tel quel.",
    templates_default_label: "Source par défaut (lecture seule)",
    templates_use_default: "Charger la valeur par défaut dans l'éditeur",
    templates_delete_confirm: "Supprimer ce modèle personnalisé ? La valeur par défaut intégrée sera utilisée. Cette action est irréversible.",
    templates_delete_submit: "Oui, supprimer",
    dashboard_title: "Tableau de bord hôte · Bookie",
    dashboard_heading: "Tableau de bord hôte",
    dashboard_lede: "Tout ce qui détermine ce que les visiteurs peuvent réserver, dans un seul espace de travail.",
    dashboard_nav_aria: "Sections de l'espace de travail",
    dashboard_event_types_link: "Types d'événement",
    dashboard_event_types_desc: "Ce que les visiteurs peuvent réserver : durée, incrément de créneau, tampons, préavis et lien vidéo.",
    dashboard_availability_link: "Disponibilités",
    dashboard_availability_desc: "Horaires hebdomadaires et exceptions ponctuelles qui conditionnent chaque créneau proposé.",
    dashboard_calendars_link: "Calendriers",
    dashboard_calendars_desc: "Les connexions CalDAV depuis lesquelles Bookie lit les temps occupés et vers lesquelles il écrit les réservations.",
    dashboard_smtp_link: "Envoi SMTP",
    dashboard_smtp_desc: "Le compte d'envoi, la vérification d'envoi et la suppression des identifiants.",
    dashboard_templates_link: "Modèles d'e-mail",
    dashboard_templates_desc: "E-mails de confirmation, de rappel et d'annulation envoyés aux visiteurs.",
    dashboard_bookings_link: "Réservations",
    dashboard_bookings_desc: "Chaque réservation avec son statut et son état de synchronisation calendrier.",
    dashboard_troubleshoot_link: "Diagnostic des disponibilités",
    dashboard_troubleshoot_desc: "Vérification en lecture seule qui explique pourquoi un créneau est proposé ou retenu.",
    smtp_title: "Configuration SMTP · Admin Bookie",
    smtp_heading: "Envoi SMTP",
    smtp_lede: "Configurez le compte sortant unique utilisé pour les e-mails de réservation. STARTTLS est obligatoire ; le mot de passe est en écriture seule et n'est jamais réaffiché.",
    smtp_status_heading: "État de la configuration",
    smtp_status_import_label: "Import historique",
    smtp_status_runtime_label: "Envoi",
    smtp_status_updated_label: "Dernière mise à jour",
    smtp_empty: "Aucun compte SMTP n'est configuré. Les e-mails de réservation restent en attente jusqu'à ce que vous testiez et enregistriez un compte valide.",
    smtp_form_heading: "Compte sortant",
    smtp_connection_legend: "Serveur",
    smtp_host_label: "Hôte SMTP",
    smtp_port_label: "Port",
    smtp_connection_hint: "Utilisez STARTTLS sur le port 587 lorsque le serveur le propose. Le TLS implicite sur le port 465 et le SMTP en clair ne sont pas pris en charge.",
    smtp_sender_label: "Adresse de l'expéditeur",
    smtp_sender_hint: "Uniquement une adresse e-mail canonique, sans nom d'affichage ni chevrons. Le message de test est envoyé à cette même adresse.",
    smtp_auth_legend: "Authentification (facultative)",
    smtp_username_label: "Nom d'utilisateur",
    smtp_username_hint: "Laissez le nom d'utilisateur et le mot de passe vides pour utiliser un relais sans authentification.",
    smtp_password_label: "Mot de passe",
    smtp_password_hint: "Saisissez toujours ici un nouveau mot de passe ; il n'est jamais prérempli. Laissez-le vide pour conserver le mot de passe enregistré lorsqu'un nom d'utilisateur est présent.",
    smtp_password_stored: "Un mot de passe est enregistré. Sa valeur n'est jamais affichée.",
    smtp_password_not_stored: "Aucun mot de passe n'est enregistré.",
    smtp_allow_private_label: "Autoriser les réseaux privés approuvés",
    smtp_allow_private_hint: "Activez cette option uniquement pour les plages RFC1918, retour local (loopback), ULA IPv6 et CGNAT/Tailscale. Les adresses link-local, de métadonnées cloud, multicast, réservées et les autres adresses non validées restent bloquées.",
    smtp_test_save_submit: "Tester et enregistrer",
    smtp_test_save_hint: "Cette action envoie un vrai e-mail de test à l'adresse de l'expéditeur. Le compte candidat ne remplace le compte actif qu'après réussite du test ; en cas d'échec, le compte précédent reste actif.",
    smtp_danger_heading: "Actions dangereuses",
    smtp_danger_lede: "Ces actions n'envoient aucun e-mail et ne nécessitent pas l'ancienne clé de chiffrement. Un nouveau test est requis avant de reprendre l'envoi des e-mails de réservation.",
    smtp_clear_auth_heading: "Supprimer l'authentification",
    smtp_clear_auth_confirm: "Supprimer le nom d'utilisateur et le mot de passe ? L'hôte, le port, l'adresse de l'expéditeur et l'autorisation réseau sont conservés, mais le compte redevient non vérifié et les e-mails de réservation restent en attente.",
    smtp_clear_auth_submit: "Oui, supprimer l'authentification",
    smtp_clear_heading: "Supprimer la configuration SMTP",
    smtp_clear_confirm: "Supprimer tout le compte SMTP ? Les e-mails de réservation restent en attente. Le marqueur d'import historique est conservé : les anciennes valeurs TOML/env ne seront pas importées à nouveau.",
    smtp_clear_submit: "Oui, supprimer la configuration SMTP",
    smtp_status_import_not_run: "Aucun résultat d'import historique n'est enregistré.",
    smtp_status_import_empty: "Aucun paramètre historique n'était présent ; l'import vide a été enregistré.",
    smtp_status_import_imported_unverified: "Importé une fois sans envoi de test. L'envoi n'est pas vérifié et les e-mails de réservation restent en attente.",
    smtp_status_import_invalid: "Les paramètres historiques sont incomplets ou invalides. Aucune configuration historique n'a été activée ; saisissez et testez un compte valide ici.",
    smtp_status_import_key_error: "Le mot de passe historique n'a pas pu être protégé car la clé SMTP est absente ou invalide. Aucune configuration historique n'a été activée.",
    smtp_status_import_existing: "Les paramètres existants du tableau de bord ont été conservés ; les valeurs historiques n'ont pas été importées.",
    smtp_status_runtime_unconfigured: "Non configuré ; les e-mails de réservation restent en attente.",
    smtp_status_runtime_unverified: "Configuration présente mais non vérifiée ; les e-mails de réservation restent en attente jusqu'à la réussite d'un test.",
    smtp_status_runtime_verified: "Le dernier test admin a réussi. Les futurs échecs d'envoi suivent la politique de nouvelle tentative normale.",
    smtp_status_runtime_key_error: "Le mot de passe enregistré ne peut pas être déchiffré avec la clé SMTP actuelle. Les e-mails de réservation restent en attente ; remplacez le mot de passe ou effacez la configuration.",
    smtp_status_runtime_invalid: "La configuration enregistrée est invalide. Les e-mails de réservation restent en attente ; testez et enregistrez un compte valide.",
    smtp_status_updated_never: "Aucune configuration enregistrée",
    smtp_error_invalid_form: "Vérifiez les champs obligatoires et soumettez à nouveau le formulaire.",
    smtp_error_empty_host: "Saisissez un hôte SMTP.",
    smtp_error_invalid_port: "Saisissez un port compris entre 1 et 65535.",
    smtp_error_invalid_sender: "Saisissez une adresse e-mail d'expéditeur valide.",
    smtp_error_display_name_sender: "N'utilisez que l'adresse e-mail dans le champ Expéditeur ; les noms d'affichage ne sont pas autorisés.",
    smtp_error_noncanonical_sender: "Utilisez l'adresse canonique de l'expéditeur, sans chevrons, commentaires ni espaces au début ou à la fin.",
    smtp_error_incomplete_auth: "Renseignez à la fois le nom d'utilisateur et le mot de passe, ou laissez les deux vides pour un relais sans authentification.",
    smtp_error_empty_username: "Saisissez un nom d'utilisateur lorsque l'authentification est utilisée.",
    smtp_error_empty_password: "Saisissez un mot de passe lorsque l'authentification est utilisée.",
    smtp_error_password_required: "Un mot de passe vide ne peut conserver qu'un secret existant. Saisissez un mot de passe ou laissez le nom d'utilisateur vide pour un relais sans authentification.",
    smtp_error_invalid_stored_settings: "La configuration SMTP enregistrée est invalide. Saisissez et testez un remplacement valide, ou effacez-la.",
    smtp_error_key: "La clé SMTP est absente ou invalide, ou le mot de passe enregistré ne peut pas être déchiffré. Aucun secret n'a été affiché ; vous pouvez toujours effacer la configuration.",
    smtp_error_save: "La modification SMTP n'a pas pu être enregistrée. Rechargez cette page pour voir l'état actuel avant de réessayer.",
    smtp_error_confirmation: "Confirmez l'action destructive avant de soumettre à nouveau.",
    smtp_error_not_configured: "SMTP n'est pas configuré ; il n'y a rien à effacer.",
    smtp_error_rate_limited: "Trop de tests SMTP ont été demandés. Patientez avant de réessayer ; cette requête n'a envoyé aucun test.",
    smtp_error_dns: "L'hôte SMTP n'a pas pu être résolu. Le compte précédent reste actif.",
    smtp_error_policy_private: "L'hôte SMTP utilise une adresse privée. Autorisez explicitement les réseaux privés approuvés ou choisissez un hôte public. Le compte précédent reste actif.",
    smtp_error_policy_blocked: "La résolution de l'hôte SMTP a retourné une adresse interdite ou non validée. Le compte précédent reste actif.",
    smtp_error_connect: "Bookie n'a pas pu se connecter au serveur SMTP. Le compte précédent reste actif.",
    smtp_error_timeout: "Le test SMTP a dépassé son délai. Le compte précédent reste actif ; consultez la boîte de l'expéditeur avant de réessayer, car le résultat peut être incertain.",
    smtp_error_start_tls: "La négociation STARTTLS ou la validation du certificat a échoué. Le compte précédent reste actif.",
    smtp_error_server: "Le serveur SMTP a rejeté le message de test ou ses identifiants. Aucune réponse du serveur n'est exposée ; le compte précédent reste actif.",
    smtp_error_build: "Le message de test n'a pas pu être construit. Le compte précédent reste actif.",
    smtp_error_outcome_unknown: "Le résultat du test est inconnu et le message a peut-être été accepté. Le compte précédent reste actif ; consultez la boîte de l'expéditeur avant de réessayer.",
    smtp_notice_test_save_success: "L'e-mail de test a été accepté et le compte SMTP testé est maintenant actif.",
    smtp_notice_clear_auth_success: "L'authentification a été supprimée. Les paramètres de connexion ont été conservés, l'envoi n'est pas vérifié et les e-mails de réservation restent en attente.",
    smtp_notice_clear_success: "La configuration SMTP a été supprimée. Les e-mails de réservation restent en attente et les valeurs historiques ne seront pas réimportées.",
    event_types_title: "Types d'événement · Admin Bookie",
    event_types_heading: "Types d'événement",
    event_types_lede: "Les types d'événement définissent ce que les visiteurs peuvent réserver et les règles que suit chaque réservation.",
    event_types_list_heading: "Types d'événement actuels",
    event_types_empty: "Aucun type d'événement pour le moment. Créez-en un ci-dessous.",
    event_types_min_unit: "min",
    event_types_new_heading: "Nouveau type d'événement",
    event_types_basics_legend: "Informations de base",
    event_types_slug_label: "Slug",
    event_types_title_label: "Titre",
    event_types_description_label: "Description",
    event_types_scheduling_legend: "Règles de planification",
    event_types_duration_label: "Durée (minutes)",
    event_types_increment_label: "Incrément de créneau (minutes)",
    event_types_buffer_before_label: "Tampon avant (minutes)",
    event_types_buffer_after_label: "Tampon après (minutes)",
    event_types_notice_label: "Préavis minimum (minutes)",
    event_types_window_label: "Fenêtre de réservation (jours)",
    event_types_video_legend: "Vidéo",
    event_types_video_mode_label: "Mode vidéo",
    event_types_video_none: "Aucun",
    event_types_video_custom: "URL personnalisée",
    event_types_jitsi_host_label: "Hôte Jitsi",
    event_types_video_template_label: "Modèle d'URL vidéo",
    event_types_create_submit: "Créer le type d'événement",
    event_types_edit_heading: "Modifier les types d'événement",
    event_types_save_submit: "Enregistrer le type d'événement",
    event_types_error_required: "Type d'événement invalide : un slug valide, un titre, une durée et un incrément de créneau sont requis.",
    event_types_error_rule_numbers: "Type d'événement invalide : les champs de règle doivent être des nombres entiers.",
    event_types_error_rule_nonnegative: "Type d'événement invalide : les champs de règle doivent être supérieurs ou égaux à zéro.",
    event_types_error_video_mode: "Type d'événement invalide : le mode vidéo doit être 'jitsi', 'custom', 'kmeet' ou 'none'.",
    event_types_error_slug_taken: "Ce slug est déjà utilisé.",
    availability_title: "Disponibilités · Admin Bookie",
    availability_heading: "Disponibilités",
    availability_lede: "Les horaires hebdomadaires et les exceptions de date décident quels créneaux la page de réservation peut proposer.",
    availability_weekly_heading: "Horaires hebdomadaires",
    availability_start_label: "Début",
    availability_end_label: "Fin",
    availability_days_label: "Jours",
    availability_weekly_hint: "Chaque jour coché conserve ses propres horaires ; les jours non cochés sont supprimés pour cette portée.",
    availability_scope_label: "Portée",
    availability_scope_global: "Global",
    availability_scope_event: "Événement",
    availability_event_id_label: "ID du type d'événement",
    availability_weekly_submit: "Enregistrer les horaires hebdomadaires",
    availability_blocks_heading: "Non disponible",
    availability_block_start_label: "Première date",
    availability_block_end_label: "Dernière date",
    availability_block_add_submit: "Ajouter le bloc",
    availability_blocks_list_heading: "Blocs existants",
    availability_blocks_empty: "Aucun bloc d'indisponibilité pour le moment.",
    availability_block_delete_confirm: "Supprimer ce bloc d'indisponibilité ? Chaque jour couvert redevient réservable.",
    availability_block_delete_submit: "Oui, supprimer",
    availability_legacy_heading: "Exceptions existantes",
    availability_legacy_empty: "Aucune exception antérieure.",
    availability_legacy_delete_confirm: "Supprimer cette exception ? La date repasse sous les horaires hebdomadaires.",
    availability_error_time_range: "Plage horaire invalide.",
    availability_error_start_before_end: "Le début doit précéder la fin.",
    availability_error_scope: "Portée de disponibilité invalide.",
    availability_error_date_override: "Exception de date invalide.",
    availability_error_block_range: "La date de fin ne doit pas précéder la date de début.",
    calendars_title: "Connexions calendrier · Admin Bookie",
    calendars_heading: "Connexions calendrier",
    calendars_lede: "Comptes CalDAV depuis lesquels Bookie lit les temps occupés et vers lesquels il écrit les réservations. Les identifiants sont en écriture seule et ne sont jamais réaffichés.",
    calendars_list_heading: "Calendriers connectés",
    calendars_empty: "Aucun calendrier connecté",
    calendars_th_url: "URL",
    calendars_th_username: "Nom d'utilisateur",
    calendars_th_enabled: "Activé",
    calendars_th_private: "Hôtes privés",
    calendars_add_heading: "Ajouter un calendrier",
    calendars_url_label: "URL CalDAV",
    calendars_username_label: "Nom d'utilisateur",
    calendars_password_label: "Mot de passe",
    calendars_allow_private_label: "Autoriser les hôtes privés",
    calendars_add_submit: "Ajouter le calendrier",
    calendars_edit_prefix: "Modifier",
    calendars_password_hint: "Laissez vide pour conserver le mot de passe actuel.",
    calendars_save_submit: "Enregistrer le calendrier",
    calendars_delete_confirm: "Supprimer ce calendrier ? Les réservations passées conserveront leur référence calendrier d'origine.",
    calendars_delete_submit: "Oui, supprimer",
    calendars_error_invalid_form: "Saisissez une URL CalDAV, un identifiant et un mot de passe valides. Les hôtes privés nécessitent une autorisation explicite.",
    bookings_title: "Réservations · Admin Bookie",
    bookings_heading: "Réservations",
    bookings_lede: "Chaque réservation avec son statut et son état de synchronisation calendrier, de la plus récente à la plus ancienne.",
    bookings_empty: "Aucune réservation pour le moment.",
    bookings_th_booking: "Réservation",
    bookings_th_attendee: "Participant",
    bookings_th_start: "Début",
    bookings_th_status: "Statut",
    bookings_th_sync: "Synchronisation calendrier",
    bookings_th_actions: "Actions",
    bookings_cancel_link: "Annuler la réservation",
    bookings_sync_pending: "Synchronisation calendrier en attente",
    bookings_sync_failed: "Échec de la synchronisation calendrier",
    bookings_sync_written: "Événement calendrier écrit",
    bookings_sync_complete: "Synchronisation calendrier terminée",
    bookings_sync_unwritten: "Aucune écriture calendrier configurée",
    bookings_sync_none: "Aucune opération calendrier",
    cancel_title: "Annuler la réservation · Admin Bookie",
    cancel_heading: "Annuler la réservation",
    cancel_lede: "Confirmez l'annulation ci-dessous. Cela notifie le participant et met en file d'attente le nettoyage calendrier.",
    cancel_summary_prefix: "Réservation n°",
    cancel_question_prefix: "Annuler la réservation n°",
    cancel_question_for: " de ",
    cancel_question_at: " du ",
    cancel_question_suffix: " ?",
    cancel_meta: "L'historique de la réservation restera disponible. Le nettoyage calendrier et les notifications seront mis en file d'attente.",
    cancel_submit: "Annuler la réservation",
    cancel_back_link: "Retour aux réservations",
    troubleshoot_title: "Diagnostic des disponibilités · Bookie",
    troubleshoot_heading: "Diagnostic des disponibilités",
    troubleshoot_lede: "Vérification en lecture seule utilisant le même moteur de disponibilités que la page de réservation.",
    troubleshoot_form_heading: "Vérifier un créneau",
    troubleshoot_event_label: "Type d'événement",
    troubleshoot_date_label: "Date",
    troubleshoot_time_label: "Heure (facultative)",
    troubleshoot_submit: "Vérifier la disponibilité",
    troubleshoot_result_heading: "Résultat",
    troubleshoot_slots_heading: "Créneaux disponibles",
    troubleshoot_back_link: "Retour au tableau de bord",
    troubleshoot_error_event: "Type d'événement invalide ou manquant. Choisissez un type d'événement actif.",
    troubleshoot_error_date: "Date invalide. Utilisez YYYY-MM-DD.",
    troubleshoot_error_time: "Heure invalide. Utilisez HH:MM ou HH:MM:SS.",
    troubleshoot_error_not_found: "Type d'événement introuvable. Choisissez un type d'événement actif.",
    troubleshoot_reason_blocked_day: "Une exception de date bloquée ferme ce jour.",
    troubleshoot_reason_outside_hours: "Aucune règle hebdomadaire, exception valide ou ouverture de grille de créneaux ne couvre cette date/heure.",
    troubleshoot_reason_booking_window: "Cette date dépasse la fenêtre de réservation anticipée du type d'événement.",
    troubleshoot_reason_min_notice: "Ce créneau se situe dans l'horizon de préavis minimum du type d'événement.",
    troubleshoot_fully_booked_prefix: "Tous les ",
    troubleshoot_fully_booked_suffix: " créneaux candidats sont pris ou chevauchent un tampon ou une plage occupée du calendrier.",
    troubleshoot_available: "Le moteur de disponibilités signale des créneaux libres pour cette demande.",
    troubleshoot_provider_health_prefix: "Santé du fournisseur : ",
    troubleshoot_provider_partial_suffix: " lecture(s) de calendrier en échec.",
    troubleshoot_provider_error_prefix: "Classe d'erreur fournisseur : ",
    troubleshoot_connection_prefix: "Connexion ",
    troubleshoot_connection_error_infix: " : erreur fournisseur persistée ",
    troubleshoot_connection_plain_infix: " : ",
    troubleshoot_connection_failures: " échec(s) consécutif(s)",
    troubleshoot_writeback_prefix: "Opération de réécriture ",
    troubleshoot_writeback_status_infix: " : statut ",
    troubleshoot_writeback_error_prefix: "Classe d'erreur de réécriture : ",
    troubleshoot_provider_no_detail: "Le fournisseur a signalé une défaillance ; aucune erreur de connexion ou de réécriture persistée n'était disponible.",
    troubleshoot_provider_explanation: "La lecture des temps occupés du calendrier a échoué. Il s'agit d'un diagnostic fournisseur/connectivité, pas d'une exclusion par règle.",
    troubleshoot_provider_corrective: "Piste corrective : vérifiez la connexion CalDAV activée, les identifiants et le réseau, puis réessayez la lecture des temps occupés.",
};

// ---------------------------------------------------------------------------
// Deutsch
// ---------------------------------------------------------------------------

static DE: AdminCopy = AdminCopy {
    shell_title: "Bookie Admin",
    skip_to_content: "Zum Inhalt springen",
    brand_sub: "Host-Arbeitsbereich",
    log_out: "Abmelden",
    nav_aria: "Host-Dashboard",
    menu: "Menü",
    footer: "Bookie Admin · selbst gehosteter Planungsbereich",
    nav_dashboard: "Übersicht",
    nav_event_types: "Termintypen",
    nav_availability: "Verfügbarkeit",
    nav_calendars: "Kalender",
    nav_smtp: "SMTP",
    nav_templates: "E-Mail-Vorlagen",
    nav_branding: "Branding",
    nav_bookings: "Buchungen",
    nav_troubleshoot: "Fehlersuche",
    login_title: "Host-Anmeldung · Bookie",
    login_heading: "Host-Anmeldung",
    login_lede: "Melden Sie sich an, um Termintypen, Verfügbarkeiten, Kalender und Buchungen zu verwalten.",
    login_error: "Ungültiger Benutzername oder Passwort. Versuchen Sie es erneut.",
    login_username_label: "Benutzername",
    login_password_label: "Passwort",
    login_submit: "Anmelden",
    branding_title: "Branding · Bookie Admin",
    branding_heading: "Branding",
    branding_lede: "Laden Sie ein Raster-Logo (PNG, JPEG oder WebP, maximal 512 KiB) hoch und/oder legen Sie einen optionalen Website-Namen fest, um ein Banner oben auf der öffentlichen Buchungsseite anzuzeigen, und wählen Sie, auf welcher Seite es sitzt. SVG-Dateien werden nicht akzeptiert.",
    branding_logo_heading: "Logo",
    branding_logo_alt: "Aktuelles Logo",
    branding_no_logo: "Kein Logo hochgeladen — das öffentliche Banner zeigt nur den Website-Namen (oder nichts, wenn auch kein Name festgelegt ist).",
    branding_logo_label: "Logo-Bild (PNG, JPEG oder WebP, max. 512 KiB)",
    branding_logo_submit: "Logo hochladen",
    branding_delete_confirm: "Aktuelles Logo löschen? Das öffentliche Banner verschwindet. Dies kann nicht rückgängig gemacht werden.",
    branding_delete_submit: "Ja, löschen",
    branding_name_heading: "Website-Name",
    branding_name_hint: "Optionaler Name, der im öffentlichen Banner neben dem Logo angezeigt wird — oder allein, wenn kein Logo hochgeladen ist. Maximal 100 Zeichen; führende und abschließende Leerzeichen werden entfernt. Leer lassen, um ihn zu löschen. Ohne Name und Logo zeigt die öffentliche Seite kein Banner.",
    branding_name_label: "Website-Name (optional, max. 100 Zeichen)",
    branding_name_submit: "Website-Namen speichern",
    branding_position_heading: "Banner-Position",
    branding_position_label: "Position auf der öffentlichen Seite",
    branding_position_left: "Links",
    branding_position_right: "Rechts",
    branding_position_submit: "Position speichern",
    branding_error_logo_missing: "Wählen Sie ein PNG-, JPEG- oder WebP-Bild zum Hochladen aus.",
    branding_error_logo_size: "Das Logo muss ein nicht leeres Bild von höchstens 512 KiB sein.",
    branding_error_unsupported: "Nicht unterstütztes Bild. Laden Sie eine Rasterdatei (PNG, JPEG oder WebP) hoch — SVG wird nicht akzeptiert.",
    branding_error_corrupt: "Die Bilddatei ist beschädigt oder abgeschnitten. Laden Sie ein gültiges PNG-, JPEG- oder WebP-Bild hoch.",
    branding_error_dimensions_prefix: "Die Bildabmessungen überschreiten das Limit von ",
    branding_error_dimensions_suffix: " Pixeln.",
    branding_error_position: "Die Position muss links oder rechts sein.",
    branding_error_name_prefix: "Der Website-Name darf höchstens ",
    branding_error_name_suffix: " Zeichen haben.",
    templates_title: "E-Mail-Vorlagen · Bookie Admin",
    templates_heading: "E-Mail-Vorlagen",
    templates_lede: "Passen Sie die E-Mails an, die Bookie versendet. Erlaubte Platzhalter stammen ausschließlich aus dem E-Mail-Kontext. Besuchernotizen und zusätzliche Teilnehmer-E-Mail-Adressen sind niemals verfügbar. Jeder Abschnitt zeigt den eingebetteten Standard: Laden Sie ihn in den Editor, um ihn wiederzuverwenden, oder löschen Sie eine Anpassung, um ihn wiederherzustellen. Es wird nichts überschrieben, bis Sie speichern.",
    templates_invalid: "Diese Vorlage enthält ungültige Platzhalter. Die Standardvorlage wird verwendet, bis das Problem behoben ist.",
    templates_prefilled: "Standard in den Editor geladen. Es wird nichts gespeichert, bis Sie auf Vorlage speichern klicken — Ihre gespeicherte Anpassung bleibt bis dahin unverändert.",
    templates_body_label: "HTML-Überschreibung",
    templates_save: "Vorlage speichern",
    templates_default_summary: "Eingebettete Standardvorlage",
    templates_default_hint: "Das versendet Bookie, wenn für diese Art keine Überschreibung gespeichert ist. Sie verwendet nur die erlaubten Platzhalter und kann daher unverändert gespeichert werden.",
    templates_default_label: "Standard-Quelltext (schreibgeschützt)",
    templates_use_default: "Standard in den Editor laden",
    templates_delete_confirm: "Diese individuelle Vorlage löschen? Die eingebettete Standardvorlage wird verwendet. Dies kann nicht rückgängig gemacht werden.",
    templates_delete_submit: "Ja, löschen",
    dashboard_title: "Host-Dashboard · Bookie",
    dashboard_heading: "Host-Dashboard",
    dashboard_lede: "Alles, was bestimmt, was Besucher buchen können, in einem Arbeitsbereich.",
    dashboard_nav_aria: "Arbeitsbereich-Bereiche",
    dashboard_event_types_link: "Termintypen",
    dashboard_event_types_desc: "Was Besucher buchen können: Dauer, Slot-Inkrement, Puffer, Vorlaufzeit und Video-Link.",
    dashboard_availability_link: "Verfügbarkeit",
    dashboard_availability_desc: "Wöchentliche Zeiten und einmalige Datumsüberschreibungen, die jeden angebotenen Slot steuern.",
    dashboard_calendars_link: "Kalender",
    dashboard_calendars_desc: "Die CalDAV-Verbindungen, aus denen Bookie Belegungszeiten liest und in die es Buchungen schreibt.",
    dashboard_smtp_link: "SMTP-Versand",
    dashboard_smtp_desc: "Das ausgehende Mailkonto, die Versandprüfung und das Entfernen der Zugangsdaten.",
    dashboard_templates_link: "E-Mail-Vorlagen",
    dashboard_templates_desc: "Bestätigungs-, Erinnerungs- und Stornierungs-E-Mails, die an Besucher gesendet werden.",
    dashboard_bookings_link: "Buchungen",
    dashboard_bookings_desc: "Jede Buchung mit ihrem Status und ihrem Kalender-Synchronisationsstatus.",
    dashboard_troubleshoot_link: "Verfügbarkeits-Fehlersuche",
    dashboard_troubleshoot_desc: "Schreibgeschützte Prüfung, die erklärt, warum ein Slot angeboten oder zurückgehalten wird.",
    smtp_title: "SMTP-Einstellungen · Bookie Admin",
    smtp_heading: "SMTP-Versand",
    smtp_lede: "Konfigurieren Sie das einzige ausgehende Konto für Buchungs-E-Mails. STARTTLS ist erforderlich; das Passwort ist nur schreibbar und wird niemals ausgegeben.",
    smtp_status_heading: "Konfigurationsstatus",
    smtp_status_import_label: "Legacy-Import",
    smtp_status_runtime_label: "Versand",
    smtp_status_updated_label: "Zuletzt aktualisiert",
    smtp_empty: "Es ist kein SMTP-Konto konfiguriert. Buchungs-E-Mails bleiben ausstehend, bis Sie ein gültiges Konto testen und speichern.",
    smtp_form_heading: "Ausgehendes Konto",
    smtp_connection_legend: "Server",
    smtp_host_label: "SMTP-Host",
    smtp_port_label: "Port",
    smtp_connection_hint: "Verwenden Sie nach Möglichkeit STARTTLS auf Port 587. Implizites TLS auf Port 465 und unverschlüsseltes SMTP werden nicht unterstützt.",
    smtp_sender_label: "Absenderadresse",
    smtp_sender_hint: "Nur eine kanonische E-Mail-Adresse ohne Anzeigenamen oder spitze Klammern. Die Testnachricht wird an dieselbe Adresse gesendet.",
    smtp_auth_legend: "Authentifizierung (optional)",
    smtp_username_label: "Benutzername",
    smtp_username_hint: "Lassen Sie Benutzername und Passwort leer, um einen Relay ohne Authentifizierung zu verwenden.",
    smtp_password_label: "Passwort",
    smtp_password_hint: "Geben Sie hier immer ein neues Passwort ein; es wird nie vorausgefüllt. Leer lassen, um das gespeicherte Passwort zu behalten, wenn ein Benutzername vorhanden ist.",
    smtp_password_stored: "Ein Passwort ist gespeichert. Sein Wert wird niemals angezeigt.",
    smtp_password_not_stored: "Es ist kein Passwort gespeichert.",
    smtp_allow_private_label: "Zugelassene private Netzwerke erlauben",
    smtp_allow_private_hint: "Nur für RFC1918-, Loopback-, IPv6-ULA- und CGNAT-/Tailscale-Bereiche aktivieren. Link-local-, Cloud-Metadaten-, Multicast-, reservierte und sonstige nicht validierte Adressen bleiben blockiert.",
    smtp_test_save_submit: "Testen und speichern",
    smtp_test_save_hint: "Dadurch wird eine echte Test-E-Mail an die Absenderadresse gesendet. Das Kandidatenkonto ersetzt das aktive Konto erst nach erfolgreichem Test; bei einem Fehler bleibt das vorherige Konto aktiv.",
    smtp_danger_heading: "Gefährliche Aktionen",
    smtp_danger_lede: "Diese Aktionen senden keine E-Mail und benötigen den alten Verschlüsselungsschlüssel nicht. Vor einem weiteren Versand von Buchungs-E-Mails ist ein neuer Test erforderlich.",
    smtp_clear_auth_heading: "Authentifizierung entfernen",
    smtp_clear_auth_confirm: "Benutzername und Passwort entfernen? Host, Port, Absenderadresse und Netzwerkfreigabe bleiben erhalten, aber das Konto gilt wieder als nicht verifiziert und Buchungs-E-Mails bleiben ausstehend.",
    smtp_clear_auth_submit: "Ja, Authentifizierung entfernen",
    smtp_clear_heading: "SMTP-Konfiguration löschen",
    smtp_clear_confirm: "Das gesamte SMTP-Konto löschen? Buchungs-E-Mails bleiben ausstehend. Die Legacy-Importmarkierung bleibt erhalten, sodass alte TOML-/Umgebungswerte nicht erneut importiert werden.",
    smtp_clear_submit: "Ja, SMTP-Konfiguration löschen",
    smtp_status_import_not_run: "Es ist kein Legacy-Import-Ergebnis gespeichert.",
    smtp_status_import_empty: "Es waren keine Legacy-Einstellungen vorhanden; der leere Import wurde gespeichert.",
    smtp_status_import_imported_unverified: "Einmal importiert, ohne einen Test zu senden. Der Versand ist nicht verifiziert und Buchungs-E-Mails bleiben ausstehend.",
    smtp_status_import_invalid: "Die Legacy-Einstellungen sind unvollständig oder ungültig. Es wurde keine Legacy-Konfiguration aktiviert; geben Sie hier ein gültiges Konto ein und testen Sie es.",
    smtp_status_import_key_error: "Das Legacy-Passwort konnte nicht geschützt werden, weil der SMTP-Schlüssel fehlt oder ungültig ist. Es wurde keine Legacy-Konfiguration aktiviert.",
    smtp_status_import_existing: "Vorhandene Dashboard-Einstellungen wurden behalten; Legacy-Werte wurden nicht importiert.",
    smtp_status_runtime_unconfigured: "Nicht konfiguriert; Buchungs-E-Mails bleiben ausstehend.",
    smtp_status_runtime_unverified: "Konfiguration vorhanden, aber nicht verifiziert; Buchungs-E-Mails bleiben bis zu einem erfolgreichen Test ausstehend.",
    smtp_status_runtime_verified: "Der letzte Admin-Test war erfolgreich. Spätere Versandfehler folgen der normalen Wiederholungsrichtlinie.",
    smtp_status_runtime_key_error: "Das gespeicherte Passwort kann mit dem aktuellen SMTP-Schlüssel nicht entschlüsselt werden. Buchungs-E-Mails bleiben ausstehend; ersetzen Sie das Passwort oder löschen Sie die Konfiguration.",
    smtp_status_runtime_invalid: "Die gespeicherte Konfiguration ist ungültig. Buchungs-E-Mails bleiben ausstehend; testen und speichern Sie ein gültiges Konto.",
    smtp_status_updated_never: "Keine gespeicherte Konfiguration",
    smtp_error_invalid_form: "Prüfen Sie die Pflichtfelder und senden Sie das Formular erneut ab.",
    smtp_error_empty_host: "Geben Sie einen SMTP-Host ein.",
    smtp_error_invalid_port: "Geben Sie einen Port zwischen 1 und 65535 ein.",
    smtp_error_invalid_sender: "Geben Sie eine gültige Absender-E-Mail-Adresse ein.",
    smtp_error_display_name_sender: "Verwenden Sie in der Absenderadresse nur die E-Mail-Adresse; Anzeigenamen sind nicht erlaubt.",
    smtp_error_noncanonical_sender: "Verwenden Sie die kanonische Absenderadresse ohne spitze Klammern, Kommentare oder Leerzeichen am Anfang und Ende.",
    smtp_error_incomplete_auth: "Geben Sie sowohl Benutzername als auch Passwort ein oder lassen Sie beide leer für einen Relay ohne Authentifizierung.",
    smtp_error_empty_username: "Geben Sie einen Benutzernamen ein, wenn die Authentifizierung verwendet wird.",
    smtp_error_empty_password: "Geben Sie ein Passwort ein, wenn die Authentifizierung verwendet wird.",
    smtp_error_password_required: "Ein leeres Passwort kann nur ein vorhandenes Geheimnis behalten. Geben Sie ein Passwort ein oder lassen Sie den Benutzernamen für einen Relay ohne Authentifizierung leer.",
    smtp_error_invalid_stored_settings: "Die gespeicherte SMTP-Konfiguration ist ungültig. Geben Sie einen gültigen Ersatz ein und testen Sie ihn, oder löschen Sie die Konfiguration.",
    smtp_error_key: "Der SMTP-Schlüssel fehlt oder ist ungültig, oder das gespeicherte Passwort kann nicht entschlüsselt werden. Es wurde kein Geheimnis angezeigt; Sie können die Konfiguration trotzdem löschen.",
    smtp_error_save: "Die SMTP-Änderung konnte nicht gespeichert werden. Laden Sie diese Seite neu, um den aktuellen Stand vor einem weiteren Versuch zu sehen.",
    smtp_error_confirmation: "Bestätigen Sie die destruktive Aktion, bevor Sie erneut absenden.",
    smtp_error_not_configured: "SMTP ist nicht konfiguriert; es gibt nichts zu löschen.",
    smtp_error_rate_limited: "Es wurden zu viele SMTP-Tests angefordert. Warten Sie vor einem weiteren Versuch; diese Anfrage hat keinen Test gesendet.",
    smtp_error_dns: "Der SMTP-Host konnte nicht aufgelöst werden. Das vorherige Konto bleibt aktiv.",
    smtp_error_policy_private: "Der SMTP-Host verwendet eine private Adresse. Erlauben Sie zugelassene private Netzwerke ausdrücklich oder wählen Sie einen öffentlichen Host. Das vorherige Konto bleibt aktiv.",
    smtp_error_policy_blocked: "Der SMTP-Host wurde zu einer verbotenen oder nicht validierten Adresse aufgelöst. Das vorherige Konto bleibt aktiv.",
    smtp_error_connect: "Bookie konnte keine Verbindung zum SMTP-Server herstellen. Das vorherige Konto bleibt aktiv.",
    smtp_error_timeout: "Der SMTP-Test hat seine Frist überschritten. Das vorherige Konto bleibt aktiv; prüfen Sie das Absender-Postfach vor einem weiteren Versuch, da das Ergebnis ungewiss sein kann.",
    smtp_error_start_tls: "Die STARTTLS-Aushandlung oder Zertifikatsprüfung ist fehlgeschlagen. Das vorherige Konto bleibt aktiv.",
    smtp_error_server: "Der SMTP-Server hat die Testnachricht oder ihre Zugangsdaten abgelehnt. Es wird keine Serverantwort ausgegeben; das vorherige Konto bleibt aktiv.",
    smtp_error_build: "Die Testnachricht konnte nicht erstellt werden. Das vorherige Konto bleibt aktiv.",
    smtp_error_outcome_unknown: "Das Testergebnis ist unbekannt und die Nachricht wurde möglicherweise angenommen. Das vorherige Konto bleibt aktiv; prüfen Sie das Absender-Postfach vor einem weiteren Versuch.",
    smtp_notice_test_save_success: "Die Test-E-Mail wurde angenommen und das getestete SMTP-Konto ist jetzt aktiv.",
    smtp_notice_clear_auth_success: "Die Authentifizierung wurde entfernt. Die Verbindungseinstellungen wurden behalten, der Versand ist nicht verifiziert und Buchungs-E-Mails bleiben ausstehend.",
    smtp_notice_clear_success: "Die SMTP-Konfiguration wurde gelöscht. Buchungs-E-Mails bleiben ausstehend und Legacy-Werte werden nicht erneut importiert.",
    event_types_title: "Termintypen · Bookie Admin",
    event_types_heading: "Termintypen",
    event_types_lede: "Termintypen legen fest, was Besucher buchen können und nach welchen Regeln jede Buchung abläuft.",
    event_types_list_heading: "Aktuelle Termintypen",
    event_types_empty: "Noch keine Termintypen vorhanden. Erstellen Sie unten einen.",
    event_types_min_unit: "Min.",
    event_types_new_heading: "Neuer Termintyp",
    event_types_basics_legend: "Grundlagen",
    event_types_slug_label: "Slug",
    event_types_title_label: "Titel",
    event_types_description_label: "Beschreibung",
    event_types_scheduling_legend: "Planungsregeln",
    event_types_duration_label: "Dauer (Minuten)",
    event_types_increment_label: "Slot-Inkrement (Minuten)",
    event_types_buffer_before_label: "Puffer davor (Minuten)",
    event_types_buffer_after_label: "Puffer danach (Minuten)",
    event_types_notice_label: "Mindestvorlaufzeit (Minuten)",
    event_types_window_label: "Buchungsfenster (Tage)",
    event_types_video_legend: "Video",
    event_types_video_mode_label: "Video-Modus",
    event_types_video_none: "Keiner",
    event_types_video_custom: "Benutzerdefinierte URL",
    event_types_jitsi_host_label: "Jitsi-Host",
    event_types_video_template_label: "Video-URL-Vorlage",
    event_types_create_submit: "Termintyp erstellen",
    event_types_edit_heading: "Termintypen bearbeiten",
    event_types_save_submit: "Termintyp speichern",
    event_types_error_required: "Ungültiger Termintyp: Ein gültiger Slug, ein Titel, eine Dauer und ein Slot-Inkrement sind erforderlich.",
    event_types_error_rule_numbers: "Ungültiger Termintyp: Die Regelfelder müssen ganze Zahlen sein.",
    event_types_error_rule_nonnegative: "Ungültiger Termintyp: Die Regelfelder müssen null oder größer sein.",
    event_types_error_video_mode: "Ungültiger Termintyp: Der Video-Modus muss 'jitsi', 'custom', 'kmeet' oder 'none' sein.",
    event_types_error_slug_taken: "Dieser Slug ist bereits vergeben.",
    availability_title: "Verfügbarkeit · Bookie Admin",
    availability_heading: "Verfügbarkeit",
    availability_lede: "Wöchentliche Zeiten und Datumsüberschreibungen bestimmen, welche Slots die Buchungsseite anbieten kann.",
    availability_weekly_heading: "Wöchentliche Zeiten",
    availability_start_label: "Beginn",
    availability_end_label: "Ende",
    availability_days_label: "Tage",
    availability_weekly_hint: "Jeder aktivierte Tag behält seine eigenen Zeiten; nicht aktivierte Tage werden für diesen Bereich entfernt.",
    availability_scope_label: "Geltungsbereich",
    availability_scope_global: "Global",
    availability_scope_event: "Termin",
    availability_event_id_label: "Termintyp-ID",
    availability_weekly_submit: "Wöchentliche Zeiten speichern",
    availability_blocks_heading: "Nicht verfügbar",
    availability_block_start_label: "Erstes Datum",
    availability_block_end_label: "Letztes Datum",
    availability_block_add_submit: "Block hinzufügen",
    availability_blocks_list_heading: "Vorhandene Blöcke",
    availability_blocks_empty: "Noch keine Sperrblöcke vorhanden.",
    availability_block_delete_confirm: "Diesen Sperrblock löschen? Alle abgedeckten Tage werden wieder buchbar.",
    availability_block_delete_submit: "Ja, löschen",
    availability_legacy_heading: "Vorhandene Ausnahmen",
    availability_legacy_empty: "Keine früheren Ausnahmen.",
    availability_legacy_delete_confirm: "Diese Ausnahme löschen? Der Tag fällt auf die wöchentlichen Zeiten zurück.",
    availability_error_time_range: "Ungültiger Zeitbereich.",
    availability_error_start_before_end: "Der Beginn muss vor dem Ende liegen.",
    availability_error_scope: "Ungültiger Verfügbarkeits-Bereich.",
    availability_error_date_override: "Ungültige Datumsüberschreibung.",
    availability_error_block_range: "Das Enddatum darf nicht vor dem Startdatum liegen.",
    calendars_title: "Kalenderverbindungen · Bookie Admin",
    calendars_heading: "Kalenderverbindungen",
    calendars_lede: "CalDAV-Konten, aus denen Bookie Belegungszeiten liest und in die es Buchungen schreibt. Zugangsdaten sind nur schreibbar und werden niemals zurückgegeben.",
    calendars_list_heading: "Verbundene Kalender",
    calendars_empty: "Keine Kalender verbunden",
    calendars_th_url: "URL",
    calendars_th_username: "Benutzername",
    calendars_th_enabled: "Aktiviert",
    calendars_th_private: "Private Hosts",
    calendars_add_heading: "Kalender hinzufügen",
    calendars_url_label: "CalDAV-URL",
    calendars_username_label: "Benutzername",
    calendars_password_label: "Passwort",
    calendars_allow_private_label: "Private Hosts erlauben",
    calendars_add_submit: "Kalender hinzufügen",
    calendars_edit_prefix: "Bearbeiten",
    calendars_password_hint: "Leer lassen, um das aktuelle Passwort zu behalten.",
    calendars_save_submit: "Kalender speichern",
    calendars_delete_confirm: "Diesen Kalender löschen? Vergangene Buchungen behalten ihre ursprüngliche Kalenderreferenz.",
    calendars_delete_submit: "Ja, löschen",
    calendars_error_invalid_form: "Geben Sie eine gültige CalDAV-URL, einen Benutzernamen und ein Passwort ein. Private Hosts erfordern eine ausdrückliche Erlaubnis.",
    bookings_title: "Buchungen · Bookie Admin",
    bookings_heading: "Buchungen",
    bookings_lede: "Jede Buchung mit ihrem Status und ihrem Kalender-Synchronisationsstatus, neueste zuerst.",
    bookings_empty: "Noch keine Buchungen vorhanden.",
    bookings_th_booking: "Buchung",
    bookings_th_attendee: "Teilnehmer",
    bookings_th_start: "Beginn",
    bookings_th_status: "Status",
    bookings_th_sync: "Kalender-Synchronisation",
    bookings_th_actions: "Aktionen",
    bookings_cancel_link: "Buchung stornieren",
    bookings_sync_pending: "Kalender-Synchronisation ausstehend",
    bookings_sync_failed: "Kalender-Synchronisation fehlgeschlagen",
    bookings_sync_written: "Kalenderereignis geschrieben",
    bookings_sync_complete: "Kalender-Synchronisation abgeschlossen",
    bookings_sync_unwritten: "Keine Kalender-Rückschreibung konfiguriert",
    bookings_sync_none: "Kein Kalender-Vorgang",
    cancel_title: "Buchung stornieren · Bookie Admin",
    cancel_heading: "Buchung stornieren",
    cancel_lede: "Bestätigen Sie die Stornierung unten. Dies benachrichtigt den Teilnehmer und reiht die Kalender-Bereinigung ein.",
    cancel_summary_prefix: "Buchung #",
    cancel_question_prefix: "Buchung #",
    cancel_question_for: " für ",
    cancel_question_at: " am ",
    cancel_question_suffix: " stornieren?",
    cancel_meta: "Der Buchungsverlauf bleibt verfügbar. Kalender-Bereinigung und Benachrichtigungen werden eingereiht.",
    cancel_submit: "Buchung stornieren",
    cancel_back_link: "Zurück zu den Buchungen",
    troubleshoot_title: "Verfügbarkeits-Fehlersuche · Bookie",
    troubleshoot_heading: "Verfügbarkeits-Fehlersuche",
    troubleshoot_lede: "Schreibgeschützte Prüfung mit derselben Verfügbarkeits-Engine wie auf der Buchungsseite.",
    troubleshoot_form_heading: "Slot prüfen",
    troubleshoot_event_label: "Termintyp",
    troubleshoot_date_label: "Datum",
    troubleshoot_time_label: "Uhrzeit (optional)",
    troubleshoot_submit: "Verfügbarkeit prüfen",
    troubleshoot_result_heading: "Ergebnis",
    troubleshoot_slots_heading: "Freie Slots",
    troubleshoot_back_link: "Zurück zum Dashboard",
    troubleshoot_error_event: "Ungültiger oder fehlender Termintyp. Wählen Sie einen aktiven Termintyp.",
    troubleshoot_error_date: "Ungültiges Datum. Verwenden Sie YYYY-MM-DD.",
    troubleshoot_error_time: "Ungültige Uhrzeit. Verwenden Sie HH:MM oder HH:MM:SS.",
    troubleshoot_error_not_found: "Termintyp nicht gefunden. Wählen Sie einen aktiven Termintyp.",
    troubleshoot_reason_blocked_day: "Eine blockierte Datumsüberschreibung schließt diesen Tag.",
    troubleshoot_reason_outside_hours: "Keine Wochenregel, gültige Überschreibung oder Slot-Raster-Öffnung deckt dieses Datum/diese Uhrzeit ab.",
    troubleshoot_reason_booking_window: "Dieses Datum liegt außerhalb des Buchungsfensters des Termintyps.",
    troubleshoot_reason_min_notice: "Dieser Slot liegt innerhalb der Mindestvorlaufzeit des Termintyps.",
    troubleshoot_fully_booked_prefix: "Alle ",
    troubleshoot_fully_booked_suffix: " Kandidaten-Slots sind vergeben oder überschneiden sich mit einem Puffer oder einer belegten Kalenderzeit.",
    troubleshoot_available: "Die Verfügbarkeits-Engine meldet freie Slots für diese Anfrage.",
    troubleshoot_provider_health_prefix: "Anbieter-Status: ",
    troubleshoot_provider_partial_suffix: " Kalender-Lesevorgang(e) fehlgeschlagen.",
    troubleshoot_provider_error_prefix: "Anbieter-Fehlerklasse: ",
    troubleshoot_connection_prefix: "Verbindung ",
    troubleshoot_connection_error_infix: ": persistierter Anbieterfehler ",
    troubleshoot_connection_plain_infix: ": ",
    troubleshoot_connection_failures: " aufeinanderfolgende(r) Fehlversuch(e)",
    troubleshoot_writeback_prefix: "Rückschreibvorgang ",
    troubleshoot_writeback_status_infix: ": Status ",
    troubleshoot_writeback_error_prefix: "Rückschreib-Fehlerklasse: ",
    troubleshoot_provider_no_detail: "Der Anbieter meldete einen Fehler; es war kein persistierter Verbindungs- oder Rückschreibfehler verfügbar.",
    troubleshoot_provider_explanation: "Das Lesen der Kalender-Belegungszeiten ist fehlgeschlagen. Dies ist eine Anbieter-/Konnektivitätsdiagnose, kein Regelausschluss.",
    troubleshoot_provider_corrective: "Korrekturpfad: Prüfen Sie die aktivierte CalDAV-Verbindung, die Zugangsdaten und das Netzwerk und wiederholen Sie dann das Lesen der Belegungszeiten.",
};

// ---------------------------------------------------------------------------
// Español
// ---------------------------------------------------------------------------

static ES: AdminCopy = AdminCopy {
    shell_title: "Administración de Bookie",
    skip_to_content: "Saltar al contenido",
    brand_sub: "Espacio del anfitrión",
    log_out: "Cerrar sesión",
    nav_aria: "Panel del anfitrión",
    menu: "Menú",
    footer: "Administración de Bookie · espacio de planificación autoalojado",
    nav_dashboard: "Panel",
    nav_event_types: "Tipos de evento",
    nav_availability: "Disponibilidad",
    nav_calendars: "Calendarios",
    nav_smtp: "SMTP",
    nav_templates: "Plantillas de correo",
    nav_branding: "Marca",
    nav_bookings: "Reservas",
    nav_troubleshoot: "Solución de problemas",
    login_title: "Acceso del anfitrión · Bookie",
    login_heading: "Acceso del anfitrión",
    login_lede: "Inicia sesión para gestionar los tipos de evento, la disponibilidad, los calendarios y las reservas.",
    login_error: "Usuario o contraseña no válidos. Inténtalo de nuevo.",
    login_username_label: "Nombre de usuario",
    login_password_label: "Contraseña",
    login_submit: "Iniciar sesión",
    branding_title: "Marca · Administración de Bookie",
    branding_heading: "Marca",
    branding_lede: "Sube un logotipo raster (PNG, JPEG o WebP, como máximo 512 KiB) y/o define un nombre de sitio opcional para mostrar un banner en la parte superior de la página pública de reservas, y elige a qué lado se coloca. Los archivos SVG no se aceptan.",
    branding_logo_heading: "Logotipo",
    branding_logo_alt: "Logotipo actual",
    branding_no_logo: "No se ha subido ningún logotipo — el banner público muestra solo el nombre del sitio (o nada si tampoco hay nombre definido).",
    branding_logo_label: "Imagen del logotipo (PNG, JPEG o WebP, máx. 512 KiB)",
    branding_logo_submit: "Subir logotipo",
    branding_delete_confirm: "¿Eliminar el logotipo actual? El banner público desaparece. Esta acción no se puede deshacer.",
    branding_delete_submit: "Sí, eliminar",
    branding_name_heading: "Nombre del sitio",
    branding_name_hint: "Nombre opcional que se muestra en el banner público junto al logotipo — o solo cuando no hay logotipo subido. Máximo 100 caracteres; se eliminan los espacios iniciales y finales. Déjalo vacío para borrarlo. Sin nombre ni logotipo, la página pública no muestra ningún banner.",
    branding_name_label: "Nombre del sitio (opcional, máx. 100 caracteres)",
    branding_name_submit: "Guardar nombre del sitio",
    branding_position_heading: "Posición del banner",
    branding_position_label: "Posición en la página pública",
    branding_position_left: "Izquierda",
    branding_position_right: "Derecha",
    branding_position_submit: "Guardar posición",
    branding_error_logo_missing: "Elige una imagen PNG, JPEG o WebP para subir.",
    branding_error_logo_size: "El logotipo debe ser una imagen no vacía de como máximo 512 KiB.",
    branding_error_unsupported: "Imagen no compatible. Sube un archivo raster PNG, JPEG o WebP — los archivos SVG no se aceptan.",
    branding_error_corrupt: "El archivo de imagen está dañado o truncado. Sube una imagen PNG, JPEG o WebP válida.",
    branding_error_dimensions_prefix: "Las dimensiones de la imagen superan el límite de ",
    branding_error_dimensions_suffix: " píxeles.",
    branding_error_position: "La posición debe ser izquierda o derecha.",
    branding_error_name_prefix: "El nombre del sitio debe tener como máximo ",
    branding_error_name_suffix: " caracteres.",
    templates_title: "Plantillas de correo · Administración de Bookie",
    templates_heading: "Plantillas de correo",
    templates_lede: "Personaliza los correos que envía Bookie. Los marcadores permitidos provienen solo del contexto del correo. Las notas de los visitantes y los correos adicionales de los asistentes nunca están disponibles. Cada sección muestra el valor predeterminado integrado: cárgalo en el editor para reutilizarlo, o elimina una personalización para restaurarlo. No se sobrescribe nada hasta que guardes.",
    templates_invalid: "Esta plantilla tiene marcadores no válidos. Se usará la plantilla predeterminada hasta que se corrija.",
    templates_prefilled: "Valor predeterminado cargado en el editor. No se guarda nada hasta que hagas clic en Guardar plantilla — tu personalización guardada permanece intacta hasta entonces.",
    templates_body_label: "Sustitución HTML",
    templates_save: "Guardar plantilla",
    templates_default_summary: "Plantilla predeterminada integrada",
    templates_default_hint: "Esto es lo que Bookie envía cuando no hay una sustitución guardada para este tipo. Solo usa los marcadores permitidos, así que puede guardarse tal cual.",
    templates_default_label: "Fuente predeterminada (solo lectura)",
    templates_use_default: "Cargar el valor predeterminado en el editor",
    templates_delete_confirm: "¿Eliminar esta plantilla personalizada? Se usará la plantilla predeterminada integrada. Esta acción no se puede deshacer.",
    templates_delete_submit: "Sí, eliminar",
    dashboard_title: "Panel del anfitrión · Bookie",
    dashboard_heading: "Panel del anfitrión",
    dashboard_lede: "Todo lo que determina lo que los visitantes pueden reservar, en un solo espacio de trabajo.",
    dashboard_nav_aria: "Secciones del espacio de trabajo",
    dashboard_event_types_link: "Tipos de evento",
    dashboard_event_types_desc: "Lo que los visitantes pueden reservar: duración, incremento de franja, márgenes, aviso y enlace de video.",
    dashboard_availability_link: "Disponibilidad",
    dashboard_availability_desc: "Horarios semanales y excepciones de fecha únicas que condicionan cada franja ofrecida.",
    dashboard_calendars_link: "Calendarios",
    dashboard_calendars_desc: "Las conexiones CalDAV de las que Bookie lee los tiempos ocupados y en las que escribe las reservas.",
    dashboard_smtp_link: "Envío SMTP",
    dashboard_smtp_desc: "La cuenta de salida, la verificación de entrega y la eliminación de credenciales.",
    dashboard_templates_link: "Plantillas de correo",
    dashboard_templates_desc: "Correos de confirmación, recordatorio y cancelación enviados a los visitantes.",
    dashboard_bookings_link: "Reservas",
    dashboard_bookings_desc: "Cada reserva con su estado y su estado de sincronización de calendario.",
    dashboard_troubleshoot_link: "Solucionador de disponibilidad",
    dashboard_troubleshoot_desc: "Comprobación de solo lectura que explica por qué una franja se ofrece o se retiene.",
    smtp_title: "Configuración SMTP · Administración de Bookie",
    smtp_heading: "Envío SMTP",
    smtp_lede: "Configura la única cuenta saliente para los correos de reserva. STARTTLS es obligatorio; la contraseña es de solo escritura y nunca se vuelve a mostrar.",
    smtp_status_heading: "Estado de la configuración",
    smtp_status_import_label: "Importación heredada",
    smtp_status_runtime_label: "Entrega",
    smtp_status_updated_label: "Última actualización",
    smtp_empty: "No hay ninguna cuenta SMTP configurada. Los correos de reserva quedan pendientes hasta que pruebes y guardes una cuenta válida.",
    smtp_form_heading: "Cuenta saliente",
    smtp_connection_legend: "Servidor",
    smtp_host_label: "Host SMTP",
    smtp_port_label: "Puerto",
    smtp_connection_hint: "Usa STARTTLS en el puerto 587 cuando el servidor lo admita. No se admite TLS implícito en el puerto 465 ni SMTP sin cifrar.",
    smtp_sender_label: "Dirección del remitente",
    smtp_sender_hint: "Solo una dirección de correo canónica, sin nombre visible ni corchetes angulares. El mensaje de prueba se dirige a esta misma dirección.",
    smtp_auth_legend: "Autenticación (opcional)",
    smtp_username_label: "Nombre de usuario",
    smtp_username_hint: "Deja el nombre de usuario y la contraseña en blanco para usar un relé sin autenticación.",
    smtp_password_label: "Contraseña",
    smtp_password_hint: "Escribe siempre aquí una contraseña nueva; nunca se rellena previamente. Déjala en blanco para conservar la contraseña guardada cuando haya un nombre de usuario.",
    smtp_password_stored: "Hay una contraseña guardada. Su valor nunca se muestra.",
    smtp_password_not_stored: "No hay ninguna contraseña guardada.",
    smtp_allow_private_label: "Permitir redes privadas aprobadas",
    smtp_allow_private_hint: "Actívala solo para rangos RFC1918, loopback, ULA IPv6 y CGNAT/Tailscale. Las direcciones link-local, de metadatos de nube, multicast, reservadas y otras no validadas siguen bloqueadas.",
    smtp_test_save_submit: "Probar y guardar",
    smtp_test_save_hint: "Se envía un correo de prueba real a la dirección del remitente. La cuenta candidata solo sustituye a la activa si la prueba tiene éxito; si falla, la cuenta anterior sigue activa.",
    smtp_danger_heading: "Acciones peligrosas",
    smtp_danger_lede: "Estas acciones no envían ningún correo ni requieren la clave de cifrado anterior. Hay que verificar la entrega de nuevo antes de reanudar los correos de reserva.",
    smtp_clear_auth_heading: "Eliminar autenticación",
    smtp_clear_auth_confirm: "¿Eliminar el nombre de usuario y la contraseña? Se conservan el host, el puerto, la dirección del remitente y el permiso de red, pero la cuenta vuelve a estar sin verificar y los correos de reserva quedan pendientes.",
    smtp_clear_auth_submit: "Sí, eliminar la autenticación",
    smtp_clear_heading: "Eliminar la configuración SMTP",
    smtp_clear_confirm: "¿Eliminar toda la cuenta SMTP? Los correos de reserva quedan pendientes. Se conserva la marca de importación heredada, por lo que los antiguos valores TOML/entorno no se volverán a importar.",
    smtp_clear_submit: "Sí, eliminar la configuración SMTP",
    smtp_status_import_not_run: "No hay ningún resultado de importación heredada registrado.",
    smtp_status_import_empty: "No había configuración heredada; se registró la importación vacía.",
    smtp_status_import_imported_unverified: "Importada una vez sin enviar una prueba. La entrega no está verificada y los correos de reserva quedan pendientes.",
    smtp_status_import_invalid: "La configuración heredada está incompleta o no es válida. No se activó ninguna configuración heredada; introduce y prueba una cuenta válida aquí.",
    smtp_status_import_key_error: "No se pudo proteger la contraseña heredada porque falta la clave SMTP o no es válida. No se activó ninguna configuración heredada.",
    smtp_status_import_existing: "Se conservó la configuración actual del panel; los valores heredados no se importaron.",
    smtp_status_runtime_unconfigured: "No configurado; los correos de reserva quedan pendientes.",
    smtp_status_runtime_unverified: "Hay configuración, pero no está verificada; los correos de reserva quedan pendientes hasta que una prueba tenga éxito.",
    smtp_status_runtime_verified: "La última prueba del administrador tuvo éxito. Los fallos de entrega posteriores siguen la política normal de reintento.",
    smtp_status_runtime_key_error: "La contraseña guardada no se puede descifrar con la clave SMTP actual. Los correos de reserva quedan pendientes; sustituye la contraseña o elimina la configuración.",
    smtp_status_runtime_invalid: "La configuración guardada no es válida. Los correos de reserva quedan pendientes; prueba y guarda una cuenta válida.",
    smtp_status_updated_never: "No hay configuración guardada",
    smtp_error_invalid_form: "Revisa los campos obligatorios y vuelve a enviar el formulario.",
    smtp_error_empty_host: "Introduce un host SMTP.",
    smtp_error_invalid_port: "Introduce un puerto entre 1 y 65535.",
    smtp_error_invalid_sender: "Introduce una dirección de correo del remitente válida.",
    smtp_error_display_name_sender: "Usa solo la dirección de correo en el remitente; no se admiten nombres visibles.",
    smtp_error_noncanonical_sender: "Usa la dirección canónica del remitente, sin corchetes angulares, comentarios ni espacios al principio o al final.",
    smtp_error_incomplete_auth: "Indica el nombre de usuario y la contraseña, o deja ambos en blanco para un relé sin autenticación.",
    smtp_error_empty_username: "Introduce un nombre de usuario cuando se use autenticación.",
    smtp_error_empty_password: "Introduce una contraseña cuando se use autenticación.",
    smtp_error_password_required: "Una contraseña en blanco solo puede conservar un secreto existente. Introduce una contraseña o deja el nombre de usuario en blanco para un relé sin autenticación.",
    smtp_error_invalid_stored_settings: "La configuración SMTP guardada no es válida. Introduce y prueba un reemplazo válido, o elimínala.",
    smtp_error_key: "Falta la clave SMTP, no es válida o no se puede descifrar la contraseña guardada. No se ha mostrado ningún secreto; todavía puedes eliminar la configuración.",
    smtp_error_save: "No se pudo guardar el cambio SMTP. Recarga esta página para ver el estado actual antes de reintentar.",
    smtp_error_confirmation: "Confirma la acción destructiva antes de volver a enviar.",
    smtp_error_not_configured: "SMTP no está configurado; no hay nada que eliminar.",
    smtp_error_rate_limited: "Se solicitaron demasiadas pruebas SMTP. Espera antes de reintentar; esta solicitud no envió ninguna prueba.",
    smtp_error_dns: "No se pudo resolver el host SMTP. La cuenta anterior sigue activa.",
    smtp_error_policy_private: "El host SMTP usa una dirección privada. Permite explícitamente las redes privadas aprobadas o elige un host público. La cuenta anterior sigue activa.",
    smtp_error_policy_blocked: "El host SMTP se resolvió en una dirección prohibida o no validada. La cuenta anterior sigue activa.",
    smtp_error_connect: "Bookie no pudo conectar con el servidor SMTP. La cuenta anterior sigue activa.",
    smtp_error_timeout: "La prueba SMTP superó su plazo. La cuenta anterior sigue activa; revisa el buzón del remitente antes de reintentar, porque el resultado puede ser incierto.",
    smtp_error_start_tls: "Falló la negociación STARTTLS o la validación del certificado. La cuenta anterior sigue activa.",
    smtp_error_server: "El servidor SMTP rechazó el mensaje de prueba o sus credenciales. No se expone ninguna respuesta del servidor; la cuenta anterior sigue activa.",
    smtp_error_build: "No se pudo crear el mensaje de prueba. La cuenta anterior sigue activa.",
    smtp_error_outcome_unknown: "El resultado de la prueba es desconocido y es posible que el mensaje se haya aceptado. La cuenta anterior sigue activa; revisa el buzón del remitente antes de reintentar.",
    smtp_notice_test_save_success: "El correo de prueba fue aceptado y la cuenta SMTP probada ya está activa.",
    smtp_notice_clear_auth_success: "Se eliminó la autenticación. Se conservó la configuración de conexión, la entrega no está verificada y los correos de reserva quedan pendientes.",
    smtp_notice_clear_success: "Se eliminó la configuración SMTP. Los correos de reserva quedan pendientes y los valores heredados no se volverán a importar.",
    event_types_title: "Tipos de evento · Administración de Bookie",
    event_types_heading: "Tipos de evento",
    event_types_lede: "Los tipos de evento definen lo que los visitantes pueden reservar y las reglas que sigue cada reserva.",
    event_types_list_heading: "Tipos de evento actuales",
    event_types_empty: "Aún no hay tipos de evento. Crea uno abajo.",
    event_types_min_unit: "min",
    event_types_new_heading: "Nuevo tipo de evento",
    event_types_basics_legend: "Datos básicos",
    event_types_slug_label: "Slug",
    event_types_title_label: "Título",
    event_types_description_label: "Descripción",
    event_types_scheduling_legend: "Reglas de programación",
    event_types_duration_label: "Duración (minutos)",
    event_types_increment_label: "Incremento de franja (minutos)",
    event_types_buffer_before_label: "Margen antes (minutos)",
    event_types_buffer_after_label: "Margen después (minutos)",
    event_types_notice_label: "Aviso mínimo (minutos)",
    event_types_window_label: "Ventana de reserva (días)",
    event_types_video_legend: "Video",
    event_types_video_mode_label: "Modo de video",
    event_types_video_none: "Ninguno",
    event_types_video_custom: "URL personalizada",
    event_types_jitsi_host_label: "Host de Jitsi",
    event_types_video_template_label: "Plantilla de URL de video",
    event_types_create_submit: "Crear tipo de evento",
    event_types_edit_heading: "Editar tipos de evento",
    event_types_save_submit: "Guardar tipo de evento",
    event_types_error_required: "Tipo de evento no válido: se requieren un slug válido, un título, una duración y un incremento de franja.",
    event_types_error_rule_numbers: "Tipo de evento no válido: los campos de regla deben ser números enteros.",
    event_types_error_rule_nonnegative: "Tipo de evento no válido: los campos de regla deben ser cero o mayores.",
    event_types_error_video_mode: "Tipo de evento no válido: el modo de video debe ser 'jitsi', 'custom', 'kmeet' o 'none'.",
    event_types_error_slug_taken: "Ese slug ya está en uso.",
    availability_title: "Disponibilidad · Administración de Bookie",
    availability_heading: "Disponibilidad",
    availability_lede: "Los horarios semanales y las excepciones de fecha deciden qué franjas puede ofrecer la página de reserva.",
    availability_weekly_heading: "Horarios semanales",
    availability_start_label: "Inicio",
    availability_end_label: "Fin",
    availability_days_label: "Días",
    availability_weekly_hint: "Cada día marcado conserva sus propios horarios; los días sin marcar se eliminan para este ámbito.",
    availability_scope_label: "Ámbito",
    availability_scope_global: "Global",
    availability_scope_event: "Evento",
    availability_event_id_label: "ID del tipo de evento",
    availability_weekly_submit: "Guardar horarios semanales",
    availability_blocks_heading: "No disponible",
    availability_block_start_label: "Primera fecha",
    availability_block_end_label: "Última fecha",
    availability_block_add_submit: "Añadir bloque",
    availability_blocks_list_heading: "Bloques existentes",
    availability_blocks_empty: "Aún no hay bloques de no disponibilidad.",
    availability_block_delete_confirm: "¿Eliminar este bloque de no disponibilidad? Cada día cubierto volverá a estar reservable.",
    availability_block_delete_submit: "Sí, eliminar",
    availability_legacy_heading: "Excepciones anteriores",
    availability_legacy_empty: "No hay excepciones anteriores.",
    availability_legacy_delete_confirm: "¿Eliminar esta excepción? La fecha volverá a los horarios semanales.",
    availability_error_time_range: "Rango horario no válido.",
    availability_error_start_before_end: "El inicio debe ser anterior al fin.",
    availability_error_scope: "Ámbito de disponibilidad no válido.",
    availability_error_date_override: "Excepción de fecha no válida.",
    availability_error_block_range: "La fecha de fin no debe ser anterior a la fecha de inicio.",
    calendars_title: "Conexiones de calendario · Administración de Bookie",
    calendars_heading: "Conexiones de calendario",
    calendars_lede: "Cuentas CalDAV de las que Bookie lee los tiempos ocupados y en las que escribe las reservas. Las credenciales son de solo escritura y nunca se vuelven a mostrar.",
    calendars_list_heading: "Calendarios conectados",
    calendars_empty: "No hay calendarios conectados",
    calendars_th_url: "URL",
    calendars_th_username: "Nombre de usuario",
    calendars_th_enabled: "Habilitado",
    calendars_th_private: "Hosts privados",
    calendars_add_heading: "Añadir calendario",
    calendars_url_label: "URL de CalDAV",
    calendars_username_label: "Nombre de usuario",
    calendars_password_label: "Contraseña",
    calendars_allow_private_label: "Permitir hosts privados",
    calendars_add_submit: "Añadir calendario",
    calendars_edit_prefix: "Editar",
    calendars_password_hint: "Déjalo en blanco para conservar la contraseña actual.",
    calendars_save_submit: "Guardar calendario",
    calendars_delete_confirm: "¿Eliminar este calendario? Las reservas pasadas conservarán su referencia de calendario original.",
    calendars_delete_submit: "Sí, eliminar",
    calendars_error_invalid_form: "Introduce una URL de CalDAV, un nombre de usuario y una contraseña válidos. Los hosts privados requieren un permiso explícito.",
    bookings_title: "Reservas · Administración de Bookie",
    bookings_heading: "Reservas",
    bookings_lede: "Cada reserva con su estado y su estado de sincronización de calendario, de la más reciente a la más antigua.",
    bookings_empty: "Aún no hay reservas.",
    bookings_th_booking: "Reserva",
    bookings_th_attendee: "Asistente",
    bookings_th_start: "Inicio",
    bookings_th_status: "Estado",
    bookings_th_sync: "Sincronización de calendario",
    bookings_th_actions: "Acciones",
    bookings_cancel_link: "Cancelar reserva",
    bookings_sync_pending: "Sincronización de calendario pendiente",
    bookings_sync_failed: "Error de sincronización de calendario",
    bookings_sync_written: "Evento de calendario escrito",
    bookings_sync_complete: "Sincronización de calendario completada",
    bookings_sync_unwritten: "No hay escritura de calendario configurada",
    bookings_sync_none: "No hay operación de calendario",
    cancel_title: "Cancelar reserva · Administración de Bookie",
    cancel_heading: "Cancelar reserva",
    cancel_lede: "Confirma la cancelación a continuación. Esto notifica al asistente y pone en cola la limpieza del calendario.",
    cancel_summary_prefix: "Reserva n°",
    cancel_question_prefix: "¿Cancelar la reserva n°",
    cancel_question_for: " de ",
    cancel_question_at: " del ",
    cancel_question_suffix: "?",
    cancel_meta: "El historial de la reserva permanecerá disponible. La limpieza del calendario y las notificaciones se pondrán en cola.",
    cancel_submit: "Cancelar reserva",
    cancel_back_link: "Volver a las reservas",
    troubleshoot_title: "Solucionador de disponibilidad · Bookie",
    troubleshoot_heading: "Solucionador de disponibilidad",
    troubleshoot_lede: "Comprobación de solo lectura que usa el mismo motor de disponibilidad que la página de reserva.",
    troubleshoot_form_heading: "Comprobar una franja",
    troubleshoot_event_label: "Tipo de evento",
    troubleshoot_date_label: "Fecha",
    troubleshoot_time_label: "Hora (opcional)",
    troubleshoot_submit: "Comprobar disponibilidad",
    troubleshoot_result_heading: "Resultado",
    troubleshoot_slots_heading: "Franjas libres",
    troubleshoot_back_link: "Volver al panel",
    troubleshoot_error_event: "Tipo de evento no válido o faltante. Elige un tipo de evento activo.",
    troubleshoot_error_date: "Fecha no válida. Usa YYYY-MM-DD.",
    troubleshoot_error_time: "Hora no válida. Usa HH:MM o HH:MM:SS.",
    troubleshoot_error_not_found: "Tipo de evento no encontrado. Elige un tipo de evento activo.",
    troubleshoot_reason_blocked_day: "Una excepción de fecha bloqueada cierra este día.",
    troubleshoot_reason_outside_hours: "Ninguna regla semanal, excepción válida o apertura de cuadrícula de franjas cubre esta fecha/hora.",
    troubleshoot_reason_booking_window: "Esta fecha está fuera de la ventana de reserva anticipada del tipo de evento.",
    troubleshoot_reason_min_notice: "Esta franja está dentro del horizonte de aviso mínimo del tipo de evento.",
    troubleshoot_fully_booked_prefix: "Todas las ",
    troubleshoot_fully_booked_suffix: " franjas candidatas están ocupadas o se solapan con un margen o un intervalo ocupado del calendario.",
    troubleshoot_available: "El motor de disponibilidad informa de franjas libres para esta solicitud.",
    troubleshoot_provider_health_prefix: "Estado del proveedor: ",
    troubleshoot_provider_partial_suffix: " lectura(s) de calendario fallida(s).",
    troubleshoot_provider_error_prefix: "Clase de error del proveedor: ",
    troubleshoot_connection_prefix: "Conexión ",
    troubleshoot_connection_error_infix: ": error de proveedor persistido ",
    troubleshoot_connection_plain_infix: ": ",
    troubleshoot_connection_failures: " fallo(s) consecutivo(s)",
    troubleshoot_writeback_prefix: "Operación de escritura ",
    troubleshoot_writeback_status_infix: ": estado ",
    troubleshoot_writeback_error_prefix: "Clase de error de escritura: ",
    troubleshoot_provider_no_detail: "El proveedor informó de un fallo; no había ningún error de conexión o escritura persistido disponible.",
    troubleshoot_provider_explanation: "La lectura de los tiempos ocupados del calendario falló. Es un diagnóstico de proveedor/conectividad, no una exclusión por regla.",
    troubleshoot_provider_corrective: "Vía correctiva: comprueba la conexión CalDAV habilitada, las credenciales y la red, y reintenta la lectura de los tiempos ocupados.",
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Every field of the table, in declaration order — keeps the
    /// non-empty sweep below honest when fields are added.
    fn fields(c: &AdminCopy) -> [&'static str; 301] {
        [
            c.shell_title,
            c.skip_to_content,
            c.brand_sub,
            c.log_out,
            c.nav_aria,
            c.menu,
            c.footer,
            c.nav_dashboard,
            c.nav_event_types,
            c.nav_availability,
            c.nav_calendars,
            c.nav_smtp,
            c.nav_templates,
            c.nav_branding,
            c.nav_bookings,
            c.nav_troubleshoot,
            c.login_title,
            c.login_heading,
            c.login_lede,
            c.login_error,
            c.login_username_label,
            c.login_password_label,
            c.login_submit,
            c.branding_title,
            c.branding_heading,
            c.branding_lede,
            c.branding_logo_heading,
            c.branding_logo_alt,
            c.branding_no_logo,
            c.branding_logo_label,
            c.branding_logo_submit,
            c.branding_delete_confirm,
            c.branding_delete_submit,
            c.branding_name_heading,
            c.branding_name_hint,
            c.branding_name_label,
            c.branding_name_submit,
            c.branding_position_heading,
            c.branding_position_label,
            c.branding_position_left,
            c.branding_position_right,
            c.branding_position_submit,
            c.branding_error_logo_missing,
            c.branding_error_logo_size,
            c.branding_error_unsupported,
            c.branding_error_corrupt,
            c.branding_error_dimensions_prefix,
            c.branding_error_dimensions_suffix,
            c.branding_error_position,
            c.branding_error_name_prefix,
            c.branding_error_name_suffix,
            c.templates_title,
            c.templates_heading,
            c.templates_lede,
            c.templates_invalid,
            c.templates_prefilled,
            c.templates_body_label,
            c.templates_save,
            c.templates_default_summary,
            c.templates_default_hint,
            c.templates_default_label,
            c.templates_use_default,
            c.templates_delete_confirm,
            c.templates_delete_submit,
            c.dashboard_title,
            c.dashboard_heading,
            c.dashboard_lede,
            c.dashboard_nav_aria,
            c.dashboard_event_types_link,
            c.dashboard_event_types_desc,
            c.dashboard_availability_link,
            c.dashboard_availability_desc,
            c.dashboard_calendars_link,
            c.dashboard_calendars_desc,
            c.dashboard_smtp_link,
            c.dashboard_smtp_desc,
            c.dashboard_templates_link,
            c.dashboard_templates_desc,
            c.dashboard_bookings_link,
            c.dashboard_bookings_desc,
            c.dashboard_troubleshoot_link,
            c.dashboard_troubleshoot_desc,
            c.smtp_title,
            c.smtp_heading,
            c.smtp_lede,
            c.smtp_status_heading,
            c.smtp_status_import_label,
            c.smtp_status_runtime_label,
            c.smtp_status_updated_label,
            c.smtp_empty,
            c.smtp_form_heading,
            c.smtp_connection_legend,
            c.smtp_host_label,
            c.smtp_port_label,
            c.smtp_connection_hint,
            c.smtp_sender_label,
            c.smtp_sender_hint,
            c.smtp_auth_legend,
            c.smtp_username_label,
            c.smtp_username_hint,
            c.smtp_password_label,
            c.smtp_password_hint,
            c.smtp_password_stored,
            c.smtp_password_not_stored,
            c.smtp_allow_private_label,
            c.smtp_allow_private_hint,
            c.smtp_test_save_submit,
            c.smtp_test_save_hint,
            c.smtp_danger_heading,
            c.smtp_danger_lede,
            c.smtp_clear_auth_heading,
            c.smtp_clear_auth_confirm,
            c.smtp_clear_auth_submit,
            c.smtp_clear_heading,
            c.smtp_clear_confirm,
            c.smtp_clear_submit,
            c.smtp_status_import_not_run,
            c.smtp_status_import_empty,
            c.smtp_status_import_imported_unverified,
            c.smtp_status_import_invalid,
            c.smtp_status_import_key_error,
            c.smtp_status_import_existing,
            c.smtp_status_runtime_unconfigured,
            c.smtp_status_runtime_unverified,
            c.smtp_status_runtime_verified,
            c.smtp_status_runtime_key_error,
            c.smtp_status_runtime_invalid,
            c.smtp_status_updated_never,
            c.smtp_error_invalid_form,
            c.smtp_error_empty_host,
            c.smtp_error_invalid_port,
            c.smtp_error_invalid_sender,
            c.smtp_error_display_name_sender,
            c.smtp_error_noncanonical_sender,
            c.smtp_error_incomplete_auth,
            c.smtp_error_empty_username,
            c.smtp_error_empty_password,
            c.smtp_error_password_required,
            c.smtp_error_invalid_stored_settings,
            c.smtp_error_key,
            c.smtp_error_save,
            c.smtp_error_confirmation,
            c.smtp_error_not_configured,
            c.smtp_error_rate_limited,
            c.smtp_error_dns,
            c.smtp_error_policy_private,
            c.smtp_error_policy_blocked,
            c.smtp_error_connect,
            c.smtp_error_timeout,
            c.smtp_error_start_tls,
            c.smtp_error_server,
            c.smtp_error_build,
            c.smtp_error_outcome_unknown,
            c.smtp_notice_test_save_success,
            c.smtp_notice_clear_auth_success,
            c.smtp_notice_clear_success,
            c.event_types_title,
            c.event_types_heading,
            c.event_types_lede,
            c.event_types_list_heading,
            c.event_types_empty,
            c.event_types_min_unit,
            c.event_types_new_heading,
            c.event_types_basics_legend,
            c.event_types_slug_label,
            c.event_types_title_label,
            c.event_types_description_label,
            c.event_types_scheduling_legend,
            c.event_types_duration_label,
            c.event_types_increment_label,
            c.event_types_buffer_before_label,
            c.event_types_buffer_after_label,
            c.event_types_notice_label,
            c.event_types_window_label,
            c.event_types_video_legend,
            c.event_types_video_mode_label,
            c.event_types_video_none,
            c.event_types_video_custom,
            c.event_types_jitsi_host_label,
            c.event_types_video_template_label,
            c.event_types_create_submit,
            c.event_types_edit_heading,
            c.event_types_save_submit,
            c.event_types_error_required,
            c.event_types_error_rule_numbers,
            c.event_types_error_rule_nonnegative,
            c.event_types_error_video_mode,
            c.event_types_error_slug_taken,
            c.availability_title,
            c.availability_heading,
            c.availability_lede,
            c.availability_weekly_heading,
            c.availability_start_label,
            c.availability_end_label,
            c.availability_days_label,
            c.availability_weekly_hint,
            c.availability_scope_label,
            c.availability_scope_global,
            c.availability_scope_event,
            c.availability_event_id_label,
            c.availability_weekly_submit,
            c.availability_blocks_heading,
            c.availability_block_start_label,
            c.availability_block_end_label,
            c.availability_block_add_submit,
            c.availability_blocks_list_heading,
            c.availability_blocks_empty,
            c.availability_block_delete_confirm,
            c.availability_block_delete_submit,
            c.availability_legacy_heading,
            c.availability_legacy_empty,
            c.availability_legacy_delete_confirm,
            c.availability_error_time_range,
            c.availability_error_start_before_end,
            c.availability_error_scope,
            c.availability_error_date_override,
            c.availability_error_block_range,
            c.calendars_title,
            c.calendars_heading,
            c.calendars_lede,
            c.calendars_list_heading,
            c.calendars_empty,
            c.calendars_th_url,
            c.calendars_th_username,
            c.calendars_th_enabled,
            c.calendars_th_private,
            c.calendars_add_heading,
            c.calendars_url_label,
            c.calendars_username_label,
            c.calendars_password_label,
            c.calendars_allow_private_label,
            c.calendars_add_submit,
            c.calendars_edit_prefix,
            c.calendars_password_hint,
            c.calendars_save_submit,
            c.calendars_delete_confirm,
            c.calendars_delete_submit,
            c.calendars_error_invalid_form,
            c.bookings_title,
            c.bookings_heading,
            c.bookings_lede,
            c.bookings_empty,
            c.bookings_th_booking,
            c.bookings_th_attendee,
            c.bookings_th_start,
            c.bookings_th_status,
            c.bookings_th_sync,
            c.bookings_th_actions,
            c.bookings_cancel_link,
            c.bookings_sync_pending,
            c.bookings_sync_failed,
            c.bookings_sync_written,
            c.bookings_sync_complete,
            c.bookings_sync_unwritten,
            c.bookings_sync_none,
            c.cancel_title,
            c.cancel_heading,
            c.cancel_lede,
            c.cancel_summary_prefix,
            c.cancel_question_prefix,
            c.cancel_question_for,
            c.cancel_question_at,
            c.cancel_question_suffix,
            c.cancel_meta,
            c.cancel_submit,
            c.cancel_back_link,
            c.troubleshoot_title,
            c.troubleshoot_heading,
            c.troubleshoot_lede,
            c.troubleshoot_form_heading,
            c.troubleshoot_event_label,
            c.troubleshoot_date_label,
            c.troubleshoot_time_label,
            c.troubleshoot_submit,
            c.troubleshoot_result_heading,
            c.troubleshoot_slots_heading,
            c.troubleshoot_back_link,
            c.troubleshoot_error_event,
            c.troubleshoot_error_date,
            c.troubleshoot_error_time,
            c.troubleshoot_error_not_found,
            c.troubleshoot_reason_blocked_day,
            c.troubleshoot_reason_outside_hours,
            c.troubleshoot_reason_booking_window,
            c.troubleshoot_reason_min_notice,
            c.troubleshoot_fully_booked_prefix,
            c.troubleshoot_fully_booked_suffix,
            c.troubleshoot_available,
            c.troubleshoot_provider_health_prefix,
            c.troubleshoot_provider_partial_suffix,
            c.troubleshoot_provider_error_prefix,
            c.troubleshoot_connection_prefix,
            c.troubleshoot_connection_error_infix,
            c.troubleshoot_connection_plain_infix,
            c.troubleshoot_connection_failures,
            c.troubleshoot_writeback_prefix,
            c.troubleshoot_writeback_status_infix,
            c.troubleshoot_writeback_error_prefix,
            c.troubleshoot_provider_no_detail,
            c.troubleshoot_provider_explanation,
            c.troubleshoot_provider_corrective,
        ]
    }

    #[test]
    fn no_field_is_empty_in_any_locale() {
        for locale in Locale::ALL {
            for (i, f) in fields(locale.admin_copy()).iter().enumerate() {
                assert!(!f.is_empty(), "locale {locale:?} field {i} is empty");
            }
        }
    }

    /// The English table must stay byte-identical to the pre-i18n hardcoded
    /// copy — existing English renders and tests depend on it.
    #[test]
    fn english_matches_legacy_hardcoded_copy() {
        let en = Locale::En.admin_copy();
        assert_eq!(en.shell_title, "Bookie admin");
        assert_eq!(en.skip_to_content, "Skip to content");
        assert_eq!(en.brand_sub, "Host workspace");
        assert_eq!(en.log_out, "Log out");
        assert_eq!(en.nav_aria, "Host dashboard");
        assert_eq!(en.menu, "Menu");
        assert_eq!(en.footer, "Bookie admin · self-hosted scheduling workspace");
        assert_eq!(en.nav_dashboard, "Dashboard");
        assert_eq!(en.nav_event_types, "Event types");
        assert_eq!(en.nav_availability, "Availability");
        assert_eq!(en.nav_calendars, "Calendars");
        assert_eq!(en.nav_templates, "Email templates");
        assert_eq!(en.nav_branding, "Branding");
        assert_eq!(en.nav_bookings, "Bookings");
        assert_eq!(en.nav_troubleshoot, "Troubleshooter");
        assert_eq!(en.login_title, "Host login · Bookie");
        assert_eq!(en.login_heading, "Host login");
        assert_eq!(
            en.login_lede,
            "Sign in to manage event types, availability, calendars and bookings."
        );
        assert_eq!(en.login_error, "Invalid username or password. Try again.");
        assert_eq!(en.login_username_label, "Username");
        assert_eq!(en.login_password_label, "Password");
        assert_eq!(en.login_submit, "Sign in");
        assert_eq!(en.branding_title, "Branding · Bookie admin");
        assert_eq!(en.branding_heading, "Branding");
        assert_eq!(
            en.branding_lede,
            "Upload a raster logo (PNG, JPEG or WebP, at most 512 KiB) and/or set an optional site name to show a banner at the top of the public booking page, and choose which side it sits on. SVG files are not accepted."
        );
        assert_eq!(en.branding_logo_heading, "Logo");
        assert_eq!(en.branding_logo_alt, "Current logo");
        assert_eq!(
            en.branding_no_logo,
            "No logo uploaded — the public banner shows the site name alone (or nothing when no name is set either)."
        );
        assert_eq!(
            en.branding_logo_label,
            "Logo image (PNG, JPEG or WebP, max 512 KiB)"
        );
        assert_eq!(en.branding_logo_submit, "Upload logo");
        assert_eq!(
            en.branding_delete_confirm,
            "Delete the current logo? The public banner disappears. This cannot be undone."
        );
        assert_eq!(en.branding_delete_submit, "Yes, delete");
        assert_eq!(en.branding_name_heading, "Site name");
        assert_eq!(
            en.branding_name_hint,
            "Optional name shown in the public banner next to the logo — or alone when no logo is uploaded. At most 100 characters; leading and trailing spaces are removed. Leave empty to clear it. With neither a name nor a logo, the public page shows no banner."
        );
        assert_eq!(
            en.branding_name_label,
            "Site name (optional, max 100 characters)"
        );
        assert_eq!(en.branding_name_submit, "Save site name");
        assert_eq!(en.branding_position_heading, "Banner position");
        assert_eq!(en.branding_position_label, "Position on the public page");
        assert_eq!(en.branding_position_left, "Left");
        assert_eq!(en.branding_position_right, "Right");
        assert_eq!(en.branding_position_submit, "Save position");
        assert_eq!(
            en.branding_error_logo_missing,
            "Choose a PNG, JPEG or WebP image to upload."
        );
        assert_eq!(
            en.branding_error_logo_size,
            "The logo must be a non-empty image of at most 512 KiB."
        );
        assert_eq!(
            en.branding_error_unsupported,
            "Unsupported image. Upload a raster PNG, JPEG or WebP file — SVG is not accepted."
        );
        assert_eq!(
            en.branding_error_corrupt,
            "The image file is corrupt or truncated. Upload a valid PNG, JPEG or WebP image."
        );
        // The two fragment pairs must re-compose the legacy hardcoded
        // messages around the runtime constants.
        assert_eq!(
            format!(
                "{}{}x{}{}",
                en.branding_error_dimensions_prefix,
                crate::http::branding::MAX_LOGO_DIMENSION,
                crate::http::branding::MAX_LOGO_DIMENSION,
                en.branding_error_dimensions_suffix
            ),
            "The image dimensions exceed the 2048x2048 pixel limit."
        );
        assert_eq!(
            en.branding_error_position,
            "Position must be left or right."
        );
        assert_eq!(
            format!(
                "{}{}{}",
                en.branding_error_name_prefix,
                crate::db::models::MAX_SITE_NAME_CHARS,
                en.branding_error_name_suffix
            ),
            "The site name must be at most 100 characters."
        );
        assert_eq!(en.templates_title, "Email templates · Bookie admin");
        assert_eq!(en.templates_heading, "Email templates");
        assert_eq!(
            en.templates_lede,
            "Override the emails Bookie sends. Allowed placeholders come only from the email context. Visitor notes and additional attendee emails are never available. Each section shows the embedded default: load it into the editor to reuse it, or delete a customization to restore it. Nothing is overwritten until you save."
        );
        assert_eq!(
            en.templates_invalid,
            "This template has invalid placeholders. The default template will be used until it's fixed."
        );
        assert_eq!(
            en.templates_prefilled,
            "Default loaded into the editor. Nothing is saved until you click Save template — your stored customization stays untouched until then."
        );
        assert_eq!(en.templates_body_label, "HTML override");
        assert_eq!(en.templates_save, "Save template");
        assert_eq!(en.templates_default_summary, "Embedded default template");
        assert_eq!(
            en.templates_default_hint,
            "This is what Bookie sends when no override is saved for this kind. It uses only the allowed placeholders, so it can be saved as-is."
        );
        assert_eq!(en.templates_default_label, "Default source (read-only)");
        assert_eq!(en.templates_use_default, "Load default into editor");
        assert_eq!(
            en.templates_delete_confirm,
            "Delete this custom template? The embedded default will be used. This cannot be undone."
        );
        assert_eq!(en.templates_delete_submit, "Yes, delete");
        assert_eq!(en.dashboard_title, "Host dashboard · Bookie");
        assert_eq!(en.dashboard_heading, "Host dashboard");
        assert_eq!(
            en.dashboard_lede,
            "Everything that shapes what visitors can book, in one workspace."
        );
        assert_eq!(en.dashboard_nav_aria, "Workspace sections");
        assert_eq!(en.dashboard_event_types_link, "Event types");
        assert_eq!(
            en.dashboard_event_types_desc,
            "What visitors can book: duration, slot increment, buffers, notice and video link."
        );
        assert_eq!(en.dashboard_availability_link, "Availability");
        assert_eq!(
            en.dashboard_availability_desc,
            "Weekly hours and one-off date overrides that gate every offered slot."
        );
        assert_eq!(en.dashboard_calendars_link, "Calendars");
        assert_eq!(
            en.dashboard_calendars_desc,
            "The CalDAV connections Bookie reads busy time from and writes bookings to."
        );
        assert_eq!(en.dashboard_templates_link, "Email templates");
        assert_eq!(
            en.dashboard_templates_desc,
            "Confirmation, reminder and cancellation emails sent to visitors."
        );
        assert_eq!(en.dashboard_bookings_link, "Bookings");
        assert_eq!(
            en.dashboard_bookings_desc,
            "Every booking with its status and calendar sync state."
        );
        assert_eq!(
            en.dashboard_troubleshoot_link,
            "Availability troubleshooter"
        );
        assert_eq!(
            en.dashboard_troubleshoot_desc,
            "Read-only check that explains why a slot is offered or withheld."
        );
        assert_eq!(en.event_types_title, "Event types · Bookie admin");
        assert_eq!(en.event_types_heading, "Event types");
        assert_eq!(
            en.event_types_lede,
            "Event types define what visitors can book and the rules each booking follows."
        );
        assert_eq!(en.event_types_list_heading, "Current event types");
        assert_eq!(
            en.event_types_empty,
            "No event types yet. Create one below."
        );
        assert_eq!(en.event_types_min_unit, "min");
        assert_eq!(en.event_types_new_heading, "New event type");
        assert_eq!(en.event_types_basics_legend, "Basics");
        assert_eq!(en.event_types_slug_label, "Slug");
        assert_eq!(en.event_types_title_label, "Title");
        assert_eq!(en.event_types_description_label, "Description");
        assert_eq!(en.event_types_scheduling_legend, "Scheduling rules");
        assert_eq!(en.event_types_duration_label, "Duration (minutes)");
        assert_eq!(en.event_types_increment_label, "Slot increment (minutes)");
        assert_eq!(
            en.event_types_buffer_before_label,
            "Buffer before (minutes)"
        );
        assert_eq!(en.event_types_buffer_after_label, "Buffer after (minutes)");
        assert_eq!(en.event_types_notice_label, "Minimum notice (minutes)");
        assert_eq!(en.event_types_window_label, "Booking window (days)");
        assert_eq!(en.event_types_video_legend, "Video");
        assert_eq!(en.event_types_video_mode_label, "Video mode");
        assert_eq!(en.event_types_video_none, "None");
        assert_eq!(en.event_types_video_custom, "Custom URL");
        assert_eq!(en.event_types_jitsi_host_label, "Jitsi host");
        assert_eq!(en.event_types_video_template_label, "Video URL template");
        assert_eq!(en.event_types_create_submit, "Create event type");
        assert_eq!(en.event_types_edit_heading, "Edit event types");
        assert_eq!(en.event_types_save_submit, "Save event type");
        assert_eq!(
            en.event_types_error_required,
            "Invalid event type: a valid slug, title, duration and slot increment are required."
        );
        assert_eq!(
            en.event_types_error_rule_numbers,
            "Invalid event type: rule fields must be whole numbers."
        );
        assert_eq!(
            en.event_types_error_rule_nonnegative,
            "Invalid event type: rule fields must be zero or greater."
        );
        assert_eq!(
            en.event_types_error_video_mode,
            "Invalid event type: video mode must be 'jitsi', 'custom', 'kmeet' or 'none'."
        );
        assert_eq!(
            en.event_types_error_slug_taken,
            "That slug is already taken."
        );
        assert_eq!(en.availability_title, "Availability · Bookie admin");
        assert_eq!(en.availability_heading, "Availability");
        assert_eq!(
            en.availability_lede,
            "Weekly hours and date overrides decide which slots the booking page can offer."
        );
        assert_eq!(en.availability_weekly_heading, "Weekly hours");
        assert_eq!(en.availability_start_label, "Start");
        assert_eq!(en.availability_end_label, "End");
        assert_eq!(en.availability_days_label, "Days");
        assert_eq!(
            en.availability_weekly_hint,
            "Each checked day keeps its own hours; unchecked days are removed for this scope."
        );
        assert_eq!(en.availability_scope_label, "Scope");
        assert_eq!(en.availability_scope_global, "Global");
        assert_eq!(en.availability_scope_event, "Event");
        assert_eq!(en.availability_event_id_label, "Event type ID");
        assert_eq!(en.availability_weekly_submit, "Save weekly hours");
        assert_eq!(en.availability_blocks_heading, "Unavailable");
        assert_eq!(en.availability_block_start_label, "First date");
        assert_eq!(en.availability_block_end_label, "Last date");
        assert_eq!(en.availability_block_add_submit, "Add block");
        assert_eq!(en.availability_blocks_list_heading, "Existing blocks");
        assert_eq!(en.availability_blocks_empty, "No unavailable blocks yet.");
        assert_eq!(
            en.availability_block_delete_confirm,
            "Delete this unavailable block? Every covered day becomes bookable again."
        );
        assert_eq!(en.availability_block_delete_submit, "Yes, delete");
        assert_eq!(en.availability_legacy_heading, "Existing exceptions");
        assert_eq!(en.availability_legacy_empty, "No earlier exceptions.");
        assert_eq!(
            en.availability_legacy_delete_confirm,
            "Delete this exception? The date falls back to the weekly hours."
        );
        assert_eq!(en.availability_error_time_range, "Invalid time range.");
        assert_eq!(
            en.availability_error_start_before_end,
            "Start must be before end."
        );
        assert_eq!(en.availability_error_scope, "Invalid availability scope.");
        assert_eq!(
            en.availability_error_date_override,
            "Invalid date override."
        );
        assert_eq!(
            en.availability_error_block_range,
            "End date must not be before start date."
        );
        assert_eq!(en.calendars_title, "Calendar connections · Bookie admin");
        assert_eq!(en.calendars_heading, "Calendar connections");
        assert_eq!(
            en.calendars_lede,
            "CalDAV accounts Bookie reads busy time from and writes bookings to. Credentials are write-only and never rendered back."
        );
        assert_eq!(en.calendars_list_heading, "Connected calendars");
        assert_eq!(en.calendars_empty, "No calendars connected");
        assert_eq!(en.calendars_th_url, "URL");
        assert_eq!(en.calendars_th_username, "Username");
        assert_eq!(en.calendars_th_enabled, "Enabled");
        assert_eq!(en.calendars_th_private, "Private hosts");
        assert_eq!(en.calendars_add_heading, "Add calendar");
        assert_eq!(en.calendars_url_label, "CalDAV URL");
        assert_eq!(en.calendars_username_label, "Username");
        assert_eq!(en.calendars_password_label, "Password");
        assert_eq!(en.calendars_allow_private_label, "Allow private hosts");
        assert_eq!(en.calendars_add_submit, "Add calendar");
        assert_eq!(en.calendars_edit_prefix, "Edit");
        assert_eq!(
            en.calendars_password_hint,
            "Leave blank to keep the current password."
        );
        assert_eq!(en.calendars_save_submit, "Save calendar");
        assert_eq!(
            en.calendars_delete_confirm,
            "Delete this calendar? Past bookings will keep their original calendar reference."
        );
        assert_eq!(en.calendars_delete_submit, "Yes, delete");
        assert_eq!(
            en.calendars_error_invalid_form,
            "Enter a valid CalDAV URL, username, and password. Private hosts require explicit permission."
        );
        assert_eq!(en.bookings_title, "Bookings · Bookie admin");
        assert_eq!(en.bookings_heading, "Bookings");
        assert_eq!(
            en.bookings_lede,
            "Every booking with its status and calendar sync state, newest first."
        );
        assert_eq!(en.bookings_empty, "No bookings yet.");
        assert_eq!(en.bookings_th_booking, "Booking");
        assert_eq!(en.bookings_th_attendee, "Attendee");
        assert_eq!(en.bookings_th_start, "Start");
        assert_eq!(en.bookings_th_status, "Status");
        assert_eq!(en.bookings_th_sync, "Calendar sync");
        assert_eq!(en.bookings_th_actions, "Actions");
        assert_eq!(en.bookings_cancel_link, "Cancel booking");
        assert_eq!(en.bookings_sync_pending, "Calendar sync pending");
        assert_eq!(en.bookings_sync_failed, "Calendar sync failed");
        assert_eq!(en.bookings_sync_written, "Calendar event written");
        assert_eq!(en.bookings_sync_complete, "Calendar sync complete");
        assert_eq!(
            en.bookings_sync_unwritten,
            "No calendar write-back configured"
        );
        assert_eq!(en.bookings_sync_none, "No calendar operation");
        assert_eq!(en.cancel_title, "Cancel booking · Bookie admin");
        assert_eq!(en.cancel_heading, "Cancel booking");
        assert_eq!(
            en.cancel_lede,
            "Confirm the cancellation below. This notifies the attendee and queues calendar cleanup."
        );
        assert_eq!(en.cancel_summary_prefix, "Booking #");
        assert_eq!(en.cancel_question_prefix, "Cancel booking #");
        assert_eq!(en.cancel_question_for, " for ");
        assert_eq!(en.cancel_question_at, " at ");
        assert_eq!(en.cancel_question_suffix, "?");
        assert_eq!(
            en.cancel_meta,
            "The booking history will remain available. Calendar cleanup and notifications will be queued."
        );
        assert_eq!(en.cancel_submit, "Cancel booking");
        assert_eq!(en.cancel_back_link, "Back to bookings");
        assert_eq!(
            en.troubleshoot_title,
            "Availability troubleshooter · Bookie"
        );
        assert_eq!(en.troubleshoot_heading, "Availability troubleshooter");
        assert_eq!(
            en.troubleshoot_lede,
            "Read-only check using the same availability engine as the booking page."
        );
        assert_eq!(en.troubleshoot_form_heading, "Check a slot");
        assert_eq!(en.troubleshoot_event_label, "Event type");
        assert_eq!(en.troubleshoot_date_label, "Date");
        assert_eq!(en.troubleshoot_time_label, "Time (optional)");
        assert_eq!(en.troubleshoot_submit, "Check availability");
        assert_eq!(en.troubleshoot_result_heading, "Result");
        assert_eq!(en.troubleshoot_slots_heading, "Open slots");
        assert_eq!(en.troubleshoot_back_link, "Back to dashboard");
        assert_eq!(
            en.troubleshoot_error_event,
            "Invalid or missing event type. Choose an active event type."
        );
        assert_eq!(en.troubleshoot_error_date, "Invalid date. Use YYYY-MM-DD.");
        assert_eq!(
            en.troubleshoot_error_time,
            "Invalid time. Use HH:MM or HH:MM:SS."
        );
        assert_eq!(
            en.troubleshoot_error_not_found,
            "Event type not found. Choose an active event type."
        );
        assert_eq!(
            en.troubleshoot_reason_blocked_day,
            "A blocked date override closes this day."
        );
        assert_eq!(
            en.troubleshoot_reason_outside_hours,
            "No weekly rule, valid override, or slot grid opening covers this date/time."
        );
        assert_eq!(
            en.troubleshoot_reason_booking_window,
            "This date is beyond the event type's advance-booking window."
        );
        assert_eq!(
            en.troubleshoot_reason_min_notice,
            "This slot is inside the event type's minimum-notice horizon."
        );
        assert_eq!(
            en.troubleshoot_available,
            "The availability engine reports open slot(s) for this request."
        );
        assert_eq!(
            en.troubleshoot_provider_no_detail,
            "The provider reported a failure; no persisted connection/write-back error was available."
        );
        assert_eq!(
            en.troubleshoot_provider_explanation,
            "Calendar busy read failed. This is a provider/connectivity diagnostic, not a rule exclusion."
        );
        assert_eq!(
            en.troubleshoot_provider_corrective,
            "Corrective path: check the enabled CalDAV connection, credentials, and network, then retry the busy read."
        );
        // The fragment fields must re-compose the legacy hardcoded
        // diagnostic lines around the runtime values.
        assert_eq!(
            format!(
                "{}{}{}",
                en.troubleshoot_fully_booked_prefix, 3, en.troubleshoot_fully_booked_suffix
            ),
            "All 3 candidate slot(s) are taken or overlap a buffer/calendar busy interval."
        );
        assert_eq!(
            format!(
                "{}{}.",
                en.troubleshoot_provider_health_prefix, "unreachable"
            ),
            "Provider health: unreachable."
        );
        assert_eq!(
            format!(
                "{}{}{}",
                en.troubleshoot_provider_health_prefix, 2, en.troubleshoot_provider_partial_suffix
            ),
            "Provider health: 2 calendar read(s) failed."
        );
        assert_eq!(
            format!("{}{}.", en.troubleshoot_provider_error_prefix, "timeout"),
            "Provider error class: timeout."
        );
        assert_eq!(
            format!(
                "{}{}{}{} ({}{}).",
                en.troubleshoot_connection_prefix,
                5,
                en.troubleshoot_connection_error_infix,
                "timeout",
                3,
                en.troubleshoot_connection_failures
            ),
            "Connection 5: persisted provider error timeout (3 consecutive failure(s))."
        );
        assert_eq!(
            format!(
                "{}{}{}{}{}.",
                en.troubleshoot_connection_prefix,
                5,
                en.troubleshoot_connection_plain_infix,
                3,
                en.troubleshoot_connection_failures
            ),
            "Connection 5: 3 consecutive failure(s)."
        );
        assert_eq!(
            format!(
                "{}{}{}{}.",
                en.troubleshoot_writeback_prefix,
                7,
                en.troubleshoot_writeback_status_infix,
                "pending"
            ),
            "Write-back operation 7: status pending."
        );
        assert_eq!(
            format!("{}{}.", en.troubleshoot_writeback_error_prefix, "auth"),
            "Write-back error class: auth."
        );
        assert_eq!(
            format!(
                "{} {}",
                "Provider health: unreachable.", en.troubleshoot_provider_corrective
            ),
            "Provider health: unreachable. Corrective path: check the enabled CalDAV connection, credentials, and network, then retry the busy read."
        );
    }

    #[test]
    fn tables_differ_across_locales() {
        // Guard against a copy-paste table duplication. Pairs whose word is
        // genuinely identical across two locales (FR/EN "Menu", EN/DE
        // "Branding") are not asserted here.
        assert_ne!(
            Locale::Fr.admin_copy().login_submit,
            Locale::En.admin_copy().login_submit
        );
        assert_ne!(
            Locale::De.admin_copy().nav_bookings,
            Locale::Es.admin_copy().nav_bookings
        );
        assert_ne!(
            Locale::Fr.admin_copy().footer,
            Locale::De.admin_copy().footer
        );
        assert_ne!(
            Locale::Es.admin_copy().skip_to_content,
            Locale::En.admin_copy().skip_to_content
        );
        assert_ne!(
            Locale::Fr.admin_copy().branding_position_submit,
            Locale::En.admin_copy().branding_position_submit
        );
        assert_ne!(
            Locale::De.admin_copy().branding_logo_submit,
            Locale::Es.admin_copy().branding_logo_submit
        );
        assert_ne!(
            Locale::Fr.admin_copy().branding_error_logo_missing,
            Locale::En.admin_copy().branding_error_logo_missing
        );
        assert_ne!(
            Locale::De.admin_copy().branding_error_corrupt,
            Locale::Es.admin_copy().branding_error_corrupt
        );
        assert_ne!(
            Locale::Fr.admin_copy().branding_error_position,
            Locale::En.admin_copy().branding_error_position
        );
        assert_ne!(
            Locale::Fr.admin_copy().templates_save,
            Locale::En.admin_copy().templates_save
        );
        assert_ne!(
            Locale::De.admin_copy().templates_use_default,
            Locale::Es.admin_copy().templates_use_default
        );
        assert_ne!(
            Locale::Fr.admin_copy().dashboard_heading,
            Locale::En.admin_copy().dashboard_heading
        );
        assert_ne!(
            Locale::De.admin_copy().dashboard_lede,
            Locale::Es.admin_copy().dashboard_lede
        );
        assert_ne!(
            Locale::Fr.admin_copy().dashboard_nav_aria,
            Locale::En.admin_copy().dashboard_nav_aria
        );
        assert_ne!(
            Locale::De.admin_copy().dashboard_event_types_link,
            Locale::Es.admin_copy().dashboard_event_types_link
        );
        assert_ne!(
            Locale::Fr.admin_copy().dashboard_troubleshoot_link,
            Locale::En.admin_copy().dashboard_troubleshoot_link
        );
        assert_ne!(
            Locale::Fr.admin_copy().event_types_create_submit,
            Locale::En.admin_copy().event_types_create_submit
        );
        assert_ne!(
            Locale::De.admin_copy().event_types_duration_label,
            Locale::Es.admin_copy().event_types_duration_label
        );
        assert_ne!(
            Locale::Fr.admin_copy().event_types_scheduling_legend,
            Locale::En.admin_copy().event_types_scheduling_legend
        );
        assert_ne!(
            Locale::De.admin_copy().event_types_min_unit,
            Locale::En.admin_copy().event_types_min_unit
        );
        assert_ne!(
            Locale::Fr.admin_copy().event_types_error_required,
            Locale::En.admin_copy().event_types_error_required
        );
        assert_ne!(
            Locale::De.admin_copy().event_types_error_rule_numbers,
            Locale::Es.admin_copy().event_types_error_rule_numbers
        );
        assert_ne!(
            Locale::Fr.admin_copy().event_types_error_rule_nonnegative,
            Locale::En.admin_copy().event_types_error_rule_nonnegative
        );
        assert_ne!(
            Locale::De.admin_copy().event_types_error_video_mode,
            Locale::Es.admin_copy().event_types_error_video_mode
        );
        assert_ne!(
            Locale::Fr.admin_copy().event_types_error_slug_taken,
            Locale::En.admin_copy().event_types_error_slug_taken
        );
        assert_ne!(
            Locale::Fr.admin_copy().availability_weekly_submit,
            Locale::En.admin_copy().availability_weekly_submit
        );
        assert_ne!(
            Locale::De.admin_copy().availability_blocks_heading,
            Locale::Es.admin_copy().availability_blocks_heading
        );
        assert_ne!(
            Locale::Fr.admin_copy().availability_weekly_hint,
            Locale::En.admin_copy().availability_weekly_hint
        );
        assert_ne!(
            Locale::De.admin_copy().availability_blocks_list_heading,
            Locale::Es.admin_copy().availability_blocks_list_heading
        );
        assert_ne!(
            Locale::Fr.admin_copy().availability_blocks_empty,
            Locale::En.admin_copy().availability_blocks_empty
        );
        assert_ne!(
            Locale::De.admin_copy().availability_block_delete_submit,
            Locale::Es.admin_copy().availability_block_delete_submit
        );
        assert_ne!(
            Locale::Fr.admin_copy().availability_error_block_range,
            Locale::En.admin_copy().availability_error_block_range
        );
        assert_ne!(
            Locale::De.admin_copy().availability_error_start_before_end,
            Locale::Es.admin_copy().availability_error_start_before_end
        );
        assert_ne!(
            Locale::De.admin_copy().availability_block_delete_confirm,
            Locale::Es.admin_copy().availability_block_delete_confirm
        );
        assert_ne!(
            Locale::Fr.admin_copy().availability_legacy_heading,
            Locale::En.admin_copy().availability_legacy_heading
        );
        assert_ne!(
            Locale::Fr.admin_copy().calendars_heading,
            Locale::En.admin_copy().calendars_heading
        );
        assert_ne!(
            Locale::De.admin_copy().calendars_save_submit,
            Locale::Es.admin_copy().calendars_save_submit
        );
        assert_ne!(
            Locale::Fr.admin_copy().calendars_delete_confirm,
            Locale::En.admin_copy().calendars_delete_confirm
        );
        assert_ne!(
            Locale::De.admin_copy().calendars_th_enabled,
            Locale::Es.admin_copy().calendars_th_enabled
        );
        assert_ne!(
            Locale::Fr.admin_copy().calendars_error_invalid_form,
            Locale::En.admin_copy().calendars_error_invalid_form
        );
        assert_ne!(
            Locale::Fr.admin_copy().bookings_heading,
            Locale::En.admin_copy().bookings_heading
        );
        assert_ne!(
            Locale::De.admin_copy().bookings_lede,
            Locale::Es.admin_copy().bookings_lede
        );
        assert_ne!(
            Locale::Fr.admin_copy().bookings_cancel_link,
            Locale::En.admin_copy().bookings_cancel_link
        );
        assert_ne!(
            Locale::De.admin_copy().bookings_th_sync,
            Locale::Es.admin_copy().bookings_th_sync
        );
        assert_ne!(
            Locale::Fr.admin_copy().bookings_sync_pending,
            Locale::En.admin_copy().bookings_sync_pending
        );
        assert_ne!(
            Locale::De.admin_copy().bookings_sync_failed,
            Locale::Es.admin_copy().bookings_sync_failed
        );
        assert_ne!(
            Locale::Fr.admin_copy().bookings_sync_written,
            Locale::En.admin_copy().bookings_sync_written
        );
        assert_ne!(
            Locale::De.admin_copy().bookings_sync_complete,
            Locale::Es.admin_copy().bookings_sync_complete
        );
        assert_ne!(
            Locale::Fr.admin_copy().bookings_sync_unwritten,
            Locale::En.admin_copy().bookings_sync_unwritten
        );
        assert_ne!(
            Locale::De.admin_copy().bookings_sync_none,
            Locale::Es.admin_copy().bookings_sync_none
        );
        assert_ne!(
            Locale::Fr.admin_copy().cancel_heading,
            Locale::En.admin_copy().cancel_heading
        );
        assert_ne!(
            Locale::De.admin_copy().cancel_lede,
            Locale::Es.admin_copy().cancel_lede
        );
        assert_ne!(
            Locale::Fr.admin_copy().cancel_submit,
            Locale::En.admin_copy().cancel_submit
        );
        assert_ne!(
            Locale::De.admin_copy().cancel_back_link,
            Locale::Es.admin_copy().cancel_back_link
        );
        assert_ne!(
            Locale::Fr.admin_copy().cancel_meta,
            Locale::En.admin_copy().cancel_meta
        );
        assert_ne!(
            Locale::Fr.admin_copy().troubleshoot_heading,
            Locale::En.admin_copy().troubleshoot_heading
        );
        assert_ne!(
            Locale::De.admin_copy().troubleshoot_submit,
            Locale::Es.admin_copy().troubleshoot_submit
        );
        assert_ne!(
            Locale::Fr.admin_copy().troubleshoot_back_link,
            Locale::En.admin_copy().troubleshoot_back_link
        );
        assert_ne!(
            Locale::De.admin_copy().troubleshoot_slots_heading,
            Locale::Es.admin_copy().troubleshoot_slots_heading
        );
        assert_ne!(
            Locale::Fr.admin_copy().troubleshoot_error_event,
            Locale::En.admin_copy().troubleshoot_error_event
        );
        assert_ne!(
            Locale::De.admin_copy().troubleshoot_error_date,
            Locale::Es.admin_copy().troubleshoot_error_date
        );
        assert_ne!(
            Locale::Fr.admin_copy().troubleshoot_reason_outside_hours,
            Locale::En.admin_copy().troubleshoot_reason_outside_hours
        );
        assert_ne!(
            Locale::De.admin_copy().troubleshoot_reason_min_notice,
            Locale::Es.admin_copy().troubleshoot_reason_min_notice
        );
        assert_ne!(
            Locale::Fr.admin_copy().troubleshoot_available,
            Locale::En.admin_copy().troubleshoot_available
        );
        assert_ne!(
            Locale::De.admin_copy().troubleshoot_fully_booked_suffix,
            Locale::Es.admin_copy().troubleshoot_fully_booked_suffix
        );
        assert_ne!(
            Locale::Fr.admin_copy().troubleshoot_provider_explanation,
            Locale::En.admin_copy().troubleshoot_provider_explanation
        );
        assert_ne!(
            Locale::De.admin_copy().troubleshoot_provider_corrective,
            Locale::Es.admin_copy().troubleshoot_provider_corrective
        );
        assert_ne!(
            Locale::Fr.admin_copy().troubleshoot_connection_error_infix,
            Locale::En.admin_copy().troubleshoot_connection_error_infix
        );
        assert_ne!(
            Locale::Fr.admin_copy().smtp_heading,
            Locale::En.admin_copy().smtp_heading
        );
        assert_ne!(
            Locale::De.admin_copy().smtp_test_save_submit,
            Locale::Es.admin_copy().smtp_test_save_submit
        );
        assert_ne!(
            Locale::Fr.admin_copy().smtp_status_runtime_unverified,
            Locale::En.admin_copy().smtp_status_runtime_unverified
        );
        assert_ne!(
            Locale::De.admin_copy().smtp_error_outcome_unknown,
            Locale::Es.admin_copy().smtp_error_outcome_unknown
        );
        assert_ne!(
            Locale::Fr.admin_copy().smtp_notice_clear_success,
            Locale::En.admin_copy().smtp_notice_clear_success
        );
        assert_ne!(
            Locale::De.admin_copy().dashboard_smtp_desc,
            Locale::Es.admin_copy().dashboard_smtp_desc
        );
    }
}
