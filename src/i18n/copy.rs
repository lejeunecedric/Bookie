//! Per-locale visitor-facing copy for the PUBLIC booking flow
//! (`/h/{host}/{event}` and its htmx fragments, confirmation, cancel,
//! token-rejection, 404 and 429 pages).
//!
//! Design rules (pinned by tests):
//! - Every string here is APPLICATION chrome. Host-entered content —
//!   event title/description, host display name, branding site name,
//!   attendee name/email/notes — is NEVER in this table and passes
//!   through untranslated by design.
//! - No blind HTML translation: templates render these fields through
//!   Askama's auto-escaping (`{{ t.field }}`); this module never touches
//!   rendered HTML.
//! - The English table is byte-identical to the pre-i18n hardcoded copy
//!   (unit-tested against the legacy constants in `http::public`), so
//!   every existing English render stays unchanged.
//! - Strings injected into inline JS or htmx `hx-on` attributes
//!   (`tz_prefix`, `booking_progress`, `confirm_button`) must not contain
//!   `'` or `"` — Askama HTML-escapes those to `&#39;`/`&quot;`, which a
//!   browser decodes back before JS parses the attribute and would break
//!   the string literal. All four tables comply; keep it that way.

use chrono::{Datelike, NaiveDate};

use super::Locale;

/// Every visitor-facing string of the public booking flow, for one
/// locale. Fields with `{placeholder}` markers are filled at render time
/// by [`fill`] — the marker names are part of the copy contract.
pub struct PublicCopy {
    // base.html
    pub footer: &'static str,
    pub language_menu: &'static str,
    // slot.html
    /// "Book time with {host}" — page header line.
    pub book_time_with: &'static str,
    /// "{duration} min · with {host}" — event meta line.
    pub meta_line: &'static str,
    /// Prefix of the tz line, also injected into the inline JS that
    /// rewrites the label on a zone switch (no quotes/apostrophes).
    pub tz_prefix: &'static str,
    pub tz_change: &'static str,
    pub tz_aria: &'static str,
    pub day_strip_aria: &'static str,
    // slots_panel.html
    pub unreachable_banner: &'static str,
    pub try_again: &'static str,
    pub fully_booked_heading: &'static str,
    /// "Every slot on {day} is booked. …"
    pub fully_booked_body: &'static str,
    pub no_availability_heading: &'static str,
    pub hint_unreachable: &'static str,
    pub hint_fully_booked: &'static str,
    pub reason_day_blocked: &'static str,
    pub reason_outside_hours: &'static str,
    pub reason_min_notice: &'static str,
    pub reason_booking_window: &'static str,
    pub part_morning: &'static str,
    pub part_afternoon: &'static str,
    pub part_evening: &'static str,
    // booking_panel.html
    pub details_heading: &'static str,
    pub booked_echo_prefix: &'static str,
    pub name_label: &'static str,
    pub email_label: &'static str,
    pub notes_label: &'static str,
    pub attendees_label: &'static str,
    pub attendees_helper: &'static str,
    /// Submit button label — also restored by the hx-on::after:request
    /// handler (no quotes/apostrophes).
    pub confirm_button: &'static str,
    /// Submitting-state label toggled by hx-on::before:request (no
    /// quotes/apostrophes).
    pub booking_progress: &'static str,
    pub err_name_required: &'static str,
    pub err_email_invalid: &'static str,
    pub err_slot_taken: &'static str,
    pub err_generic_submit: &'static str,
    pub err_server: &'static str,
    // confirmation.html
    pub booked_heading: &'static str,
    pub when_label: &'static str,
    pub host_label: &'static str,
    pub you_label: &'static str,
    pub video_label: &'static str,
    pub conf_notes_label: &'static str,
    pub add_to_calendar: &'static str,
    /// "A confirmation email will arrive at {email} …"
    pub confirm_email_note: &'static str,
    pub reschedule_link: &'static str,
    pub cancel_link: &'static str,
    /// "← Back to {host}'s page"
    pub back_to_host_page: &'static str,
    pub rescheduled_banner: &'static str,
    /// Appended to the visitor-zone time when it differs from the host
    /// zone: " · 09:00 host time".
    pub host_time_suffix: &'static str,
    // cancelled.html
    pub cancelled_title: &'static str,
    pub cancelled_heading: &'static str,
    /// "The booking for {email} has been cancelled. …"
    pub cancelled_body: &'static str,
    pub back_to_booking: &'static str,
    // token_rejected.html
    pub link_rejected_title: &'static str,
    pub rejected_expired_heading: &'static str,
    pub rejected_expired_body: &'static str,
    pub rejected_used_heading: &'static str,
    pub rejected_used_body: &'static str,
    pub rejected_wrong_heading: &'static str,
    /// Split around the localized `issuing_action` value:
    /// prefix + action + suffix.
    pub rejected_wrong_body_prefix: &'static str,
    pub rejected_wrong_body_suffix: &'static str,
    pub action_reschedule_or_cancel: &'static str,
    pub action_other: &'static str,
    // error_404.html (also the token_rejected fallback branch)
    pub not_found_title: &'static str,
    pub not_found_heading: &'static str,
    pub not_found_body: &'static str,
    // rate_limited.html
    pub slow_down_title: &'static str,
    pub slow_down_heading: &'static str,
    /// "You've made too many requests … in about {n} seconds."
    pub slow_down_body: &'static str,
}

/// Fill `{placeholder}` markers in an app-copy template with runtime
/// values. The template is always an app-controlled constant from
/// [`PublicCopy`]; the values are host/visitor data — user text is only
/// ever a VALUE, never treated as a template.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut remaining = template;
    while let Some(open) = remaining.find('{') {
        out.push_str(&remaining[..open]);
        let marker = &remaining[open..];
        let Some(close) = marker.find('}') else {
            out.push_str(marker);
            return out;
        };
        let key = &marker[1..close];
        if let Some((_, value)) = values.iter().find(|(candidate, _)| *candidate == key) {
            out.push_str(value);
        } else {
            out.push_str(&marker[..=close]);
        }
        remaining = &marker[close + 1..];
    }
    out.push_str(remaining);
    out
}

/// Weekday (Mon-first) + month (Jan-first) short-name tables per locale.
/// chrono's `%a`/`%b` are English-only, so the public flow formats dates
/// from these tables instead.
fn name_tables(locale: Locale) -> (&'static [&'static str; 7], &'static [&'static str; 12]) {
    match locale {
        Locale::En => (
            &["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
            &[
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ],
        ),
        Locale::Fr => (
            &["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."],
            &[
                "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.",
                "nov.", "déc.",
            ],
        ),
        Locale::De => (
            &["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"],
            &[
                "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.",
                "Nov.", "Dez.",
            ],
        ),
        Locale::Es => (
            &["lun.", "mar.", "mié.", "jue.", "vie.", "sáb.", "dom."],
            &[
                "ene.", "feb.", "mar.", "abr.", "may.", "jun.", "jul.", "ago.", "sept.", "oct.",
                "nov.", "dic.",
            ],
        ),
    }
}

/// "Mon 7 Dec" — the day-strip chip label and selection-echo date part,
/// localized. Replaces chrono's English-only `%a %-d %b`; the English
/// output is byte-identical to the old format.
pub fn format_day_label(locale: Locale, day: NaiveDate) -> String {
    let (wd, mo) = name_tables(locale);
    format!(
        "{} {} {}",
        wd[day.weekday().num_days_from_monday() as usize],
        day.day(),
        mo[day.month0() as usize]
    )
}

/// "Mon 7 Dec 2026" — the confirmation page's when-label date part
/// (replaces `%a %-d %b %Y`).
pub fn format_day_label_year(locale: Locale, day: NaiveDate) -> String {
    let (wd, mo) = name_tables(locale);
    format!(
        "{} {} {} {}",
        wd[day.weekday().num_days_from_monday() as usize],
        day.day(),
        mo[day.month0() as usize],
        day.year()
    )
}

impl Locale {
    /// The public-flow copy table for this locale.
    pub fn public_copy(self) -> &'static PublicCopy {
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

static EN: PublicCopy = PublicCopy {
    footer: "Booked with Bookie · self-hosted",
    language_menu: "Choose language",
    book_time_with: "Book time with {host}",
    meta_line: "{duration} min · with {host}",
    tz_prefix: "Showing times in ",
    tz_change: "change",
    tz_aria: "Choose your timezone",
    day_strip_aria: "Choose a day",
    unreachable_banner: "Calendar temporarily unavailable — no slots can be shown right now. Please try again shortly.",
    try_again: "Try again",
    fully_booked_heading: "Fully booked",
    fully_booked_body: "Every slot on {day} is booked. Try another day on the strip, or a different event type.",
    no_availability_heading: "No availability",
    hint_unreachable: "Calendar temporarily unavailable",
    hint_fully_booked: "Fully booked",
    reason_day_blocked: "Day blocked",
    reason_outside_hours: "Outside your available hours",
    reason_min_notice: "Booked out of advance window",
    reason_booking_window: "Outside the booking window",
    part_morning: "Morning",
    part_afternoon: "Afternoon",
    part_evening: "Evening",
    details_heading: "Your details",
    booked_echo_prefix: "Booked: ",
    name_label: "Name",
    email_label: "Email",
    notes_label: "Notes (optional)",
    attendees_label: "Additional attendees (optional)",
    attendees_helper: "Comma-separated email addresses",
    confirm_button: "Confirm booking",
    booking_progress: "Booking…",
    err_name_required: "Please tell us your name.",
    err_email_invalid: "That doesn't look like an email address.",
    err_slot_taken: "That slot was just booked by someone else. Pick another time — the list is up to date.",
    err_generic_submit: "Something went wrong and your booking wasn't saved. Try again — if it keeps happening, let the host know.",
    err_server: "The server hit an unexpected error. Try again in a moment.",
    booked_heading: "You're booked!",
    when_label: "When",
    host_label: "Host",
    you_label: "You",
    video_label: "Video",
    conf_notes_label: "Notes",
    add_to_calendar: "Add to calendar (.ics)",
    confirm_email_note: "A confirmation email will arrive at {email} once the host enables email.",
    reschedule_link: "Reschedule",
    cancel_link: "Cancel",
    back_to_host_page: "← Back to {host}'s page",
    rescheduled_banner: "Your meeting has been rescheduled.",
    host_time_suffix: "host time",
    cancelled_title: "Booking cancelled",
    cancelled_heading: "This booking is cancelled",
    cancelled_body: "The booking for {email} has been cancelled. The slot is now available for others to book.",
    back_to_booking: "← Back to the booking page",
    link_rejected_title: "Link rejected",
    rejected_expired_heading: "This link has expired",
    rejected_expired_body: "Reschedule and cancel links stop working once your meeting starts. Book a new slot if you still need this meeting.",
    rejected_used_heading: "This link has already been used",
    rejected_used_body: "Each link works only once. If you need to change or cancel this booking, open your latest confirmation page.",
    rejected_wrong_heading: "This link is for a different action",
    rejected_wrong_body_prefix: "This token was issued for ",
    rejected_wrong_body_suffix: ", not the action you requested. Open your latest confirmation page for the right link.",
    action_reschedule_or_cancel: "reschedule or cancel",
    action_other: "the other action",
    not_found_title: "Page not found",
    not_found_heading: "Page not found",
    not_found_body: "We couldn't find that booking page. The link may be out of date.",
    slow_down_title: "Slow down a little",
    slow_down_heading: "Slow down a little",
    slow_down_body: "You've made too many requests from this address. Try again in about {n} seconds.",
};

// ---------------------------------------------------------------------------
// Français
// ---------------------------------------------------------------------------

static FR: PublicCopy = PublicCopy {
    footer: "Réservé avec Bookie · auto-hébergé",
    language_menu: "Choisir la langue",
    book_time_with: "Prendre rendez-vous avec {host}",
    meta_line: "{duration} min · avec {host}",
    tz_prefix: "Horaires affichés : ",
    tz_change: "changer",
    tz_aria: "Choisissez votre fuseau horaire",
    day_strip_aria: "Choisissez un jour",
    unreachable_banner: "Calendrier temporairement indisponible — aucun créneau ne peut être affiché pour le moment. Veuillez réessayer sous peu.",
    try_again: "Réessayer",
    fully_booked_heading: "Complet",
    fully_booked_body: "Tous les créneaux du {day} sont réservés. Essayez un autre jour dans la liste, ou un autre type de rendez-vous.",
    no_availability_heading: "Aucune disponibilité",
    hint_unreachable: "Calendrier temporairement indisponible",
    hint_fully_booked: "Complet",
    reason_day_blocked: "Jour bloqué",
    reason_outside_hours: "En dehors de vos heures de disponibilité",
    reason_min_notice: "Réservation hors du délai de préavis",
    reason_booking_window: "En dehors de la période de réservation",
    part_morning: "Matin",
    part_afternoon: "Après-midi",
    part_evening: "Soir",
    details_heading: "Vos coordonnées",
    booked_echo_prefix: "Réservé : ",
    name_label: "Nom",
    email_label: "E-mail",
    notes_label: "Notes (facultatif)",
    attendees_label: "Participants supplémentaires (facultatif)",
    attendees_helper: "Adresses e-mail séparées par des virgules",
    confirm_button: "Confirmer la réservation",
    booking_progress: "Réservation…",
    err_name_required: "Merci d'indiquer votre nom.",
    err_email_invalid: "Cette adresse e-mail semble invalide.",
    err_slot_taken: "Ce créneau vient d'être réservé par quelqu'un d'autre. Choisissez un autre horaire — la liste est à jour.",
    err_generic_submit: "Une erreur est survenue et votre réservation n'a pas été enregistrée. Réessayez — si le problème persiste, prévenez l'hôte.",
    err_server: "Le serveur a rencontré une erreur inattendue. Réessayez dans un instant.",
    booked_heading: "C'est réservé !",
    when_label: "Quand",
    host_label: "Hôte",
    you_label: "Vous",
    video_label: "Vidéo",
    conf_notes_label: "Notes",
    add_to_calendar: "Ajouter au calendrier (.ics)",
    confirm_email_note: "Un e-mail de confirmation arrivera à {email} une fois que l'hôte aura activé les e-mails.",
    reschedule_link: "Reprogrammer",
    cancel_link: "Annuler",
    back_to_host_page: "← Retour à la page de {host}",
    rescheduled_banner: "Votre rendez-vous a été reprogrammé.",
    host_time_suffix: "heure de l'hôte",
    cancelled_title: "Réservation annulée",
    cancelled_heading: "Cette réservation est annulée",
    cancelled_body: "La réservation de {email} a été annulée. Le créneau est de nouveau disponible pour d'autres personnes.",
    back_to_booking: "← Retour à la page de réservation",
    link_rejected_title: "Lien refusé",
    rejected_expired_heading: "Ce lien a expiré",
    rejected_expired_body: "Les liens de reprogrammation et d'annulation cessent de fonctionner une fois le rendez-vous commencé. Réservez un nouveau créneau si vous avez toujours besoin de ce rendez-vous.",
    rejected_used_heading: "Ce lien a déjà été utilisé",
    rejected_used_body: "Chaque lien ne fonctionne qu'une seule fois. Si vous devez modifier ou annuler cette réservation, ouvrez votre dernière page de confirmation.",
    rejected_wrong_heading: "Ce lien correspond à une autre action",
    rejected_wrong_body_prefix: "Ce jeton a été émis pour ",
    rejected_wrong_body_suffix: ", pas pour l'action demandée. Ouvrez votre dernière page de confirmation pour obtenir le bon lien.",
    action_reschedule_or_cancel: "la reprogrammation ou l'annulation",
    action_other: "l'autre action",
    not_found_title: "Page introuvable",
    not_found_heading: "Page introuvable",
    not_found_body: "Nous n'avons pas trouvé cette page de réservation. Le lien est peut-être périmé.",
    slow_down_title: "Un peu de patience",
    slow_down_heading: "Un peu de patience",
    slow_down_body: "Vous avez envoyé trop de requêtes depuis cette adresse. Réessayez dans environ {n} secondes.",
};

// ---------------------------------------------------------------------------
// Deutsch
// ---------------------------------------------------------------------------

static DE: PublicCopy = PublicCopy {
    footer: "Gebucht mit Bookie · selbst gehostet",
    language_menu: "Sprache auswählen",
    book_time_with: "Termin bei {host} buchen",
    meta_line: "{duration} Min. · mit {host}",
    tz_prefix: "Zeiten in ",
    tz_change: "ändern",
    tz_aria: "Zeitzone auswählen",
    day_strip_aria: "Tag auswählen",
    unreachable_banner: "Kalender vorübergehend nicht erreichbar — derzeit können keine Termine angezeigt werden. Bitte versuchen Sie es gleich erneut.",
    try_again: "Erneut versuchen",
    fully_booked_heading: "Ausgebucht",
    fully_booked_body: "Alle Termine am {day} sind belegt. Wähle einen anderen Tag in der Leiste oder einen anderen Termintyp.",
    no_availability_heading: "Keine Verfügbarkeit",
    hint_unreachable: "Kalender vorübergehend nicht erreichbar",
    hint_fully_booked: "Ausgebucht",
    reason_day_blocked: "Tag gesperrt",
    reason_outside_hours: "Außerhalb deiner verfügbaren Zeiten",
    reason_min_notice: "Außerhalb der Vorlaufzeit",
    reason_booking_window: "Außerhalb des Buchungszeitraums",
    part_morning: "Vormittag",
    part_afternoon: "Nachmittag",
    part_evening: "Abend",
    details_heading: "Deine Daten",
    booked_echo_prefix: "Gebucht: ",
    name_label: "Name",
    email_label: "E-Mail",
    notes_label: "Notizen (optional)",
    attendees_label: "Weitere Teilnehmer (optional)",
    attendees_helper: "E-Mail-Adressen, durch Kommas getrennt",
    confirm_button: "Buchung bestätigen",
    booking_progress: "Buchung…",
    err_name_required: "Bitte gib deinen Namen an.",
    err_email_invalid: "Das sieht nicht nach einer E-Mail-Adresse aus.",
    err_slot_taken: "Dieser Termin wurde gerade von jemand anderem gebucht. Wähle eine andere Zeit — die Liste ist aktuell.",
    err_generic_submit: "Etwas ist schiefgelaufen und deine Buchung wurde nicht gespeichert. Versuch es erneut — wenn es weiter passiert, sag dem Gastgeber Bescheid.",
    err_server: "Der Server hatte einen unerwarteten Fehler. Versuch es gleich erneut.",
    booked_heading: "Gebucht!",
    when_label: "Wann",
    host_label: "Gastgeber",
    you_label: "Du",
    video_label: "Video",
    conf_notes_label: "Notizen",
    add_to_calendar: "Zum Kalender hinzufügen (.ics)",
    confirm_email_note: "Eine Bestätigungs-E-Mail wird an {email} gesendet, sobald der Gastgeber E-Mail aktiviert.",
    reschedule_link: "Verschieben",
    cancel_link: "Absagen",
    back_to_host_page: "← Zurück zur Seite von {host}",
    rescheduled_banner: "Dein Termin wurde verschoben.",
    host_time_suffix: "Ortszeit des Gastgebers",
    cancelled_title: "Buchung storniert",
    cancelled_heading: "Diese Buchung ist storniert",
    cancelled_body: "Die Buchung für {email} wurde storniert. Der Termin ist wieder für andere frei.",
    back_to_booking: "← Zurück zur Buchungsseite",
    link_rejected_title: "Link abgelehnt",
    rejected_expired_heading: "Dieser Link ist abgelaufen",
    rejected_expired_body: "Links zum Verschieben und Absagen funktionieren nicht mehr, sobald der Termin beginnt. Buche einen neuen Termin, wenn du diesen noch brauchst.",
    rejected_used_heading: "Dieser Link wurde bereits verwendet",
    rejected_used_body: "Jeder Link funktioniert nur einmal. Wenn du diese Buchung ändern oder absagen musst, öffne deine neueste Bestätigungsseite.",
    rejected_wrong_heading: "Dieser Link ist für eine andere Aktion",
    rejected_wrong_body_prefix: "Dieses Token wurde für ",
    rejected_wrong_body_suffix: " ausgestellt, nicht für die gewünschte Aktion. Öffne deine neueste Bestätigungsseite für den richtigen Link.",
    action_reschedule_or_cancel: "Verschieben oder Absagen",
    action_other: "die andere Aktion",
    not_found_title: "Seite nicht gefunden",
    not_found_heading: "Seite nicht gefunden",
    not_found_body: "Wir konnten diese Buchungsseite nicht finden. Der Link ist möglicherweise veraltet.",
    slow_down_title: "Etwas langsamer",
    slow_down_heading: "Etwas langsamer",
    slow_down_body: "Du hast zu viele Anfragen von dieser Adresse gesendet. Versuch es in etwa {n} Sekunden erneut.",
};

// ---------------------------------------------------------------------------
// Español
// ---------------------------------------------------------------------------

static ES: PublicCopy = PublicCopy {
    footer: "Reservado con Bookie · autoalojado",
    language_menu: "Elegir idioma",
    book_time_with: "Reserva una cita con {host}",
    meta_line: "{duration} min · con {host}",
    tz_prefix: "Horarios en ",
    tz_change: "cambiar",
    tz_aria: "Elige tu zona horaria",
    day_strip_aria: "Elige un día",
    unreachable_banner: "Calendario no disponible temporalmente — ahora mismo no se pueden mostrar horarios. Inténtalo de nuevo en breve.",
    try_again: "Inténtalo de nuevo",
    fully_booked_heading: "Completo",
    fully_booked_body: "Todos los horarios del {day} están reservados. Prueba otro día en la lista u otro tipo de cita.",
    no_availability_heading: "Sin disponibilidad",
    hint_unreachable: "Calendario no disponible temporalmente",
    hint_fully_booked: "Completo",
    reason_day_blocked: "Día bloqueado",
    reason_outside_hours: "Fuera de tu horario disponible",
    reason_min_notice: "Fuera del plazo de antelación",
    reason_booking_window: "Fuera del período de reserva",
    part_morning: "Mañana",
    part_afternoon: "Tarde",
    part_evening: "Noche",
    details_heading: "Tus datos",
    booked_echo_prefix: "Reservado: ",
    name_label: "Nombre",
    email_label: "Correo electrónico",
    notes_label: "Notas (opcional)",
    attendees_label: "Asistentes adicionales (opcional)",
    attendees_helper: "Direcciones de correo separadas por comas",
    confirm_button: "Confirmar reserva",
    booking_progress: "Reservando…",
    err_name_required: "Indícanos tu nombre.",
    err_email_invalid: "Esa dirección de correo no parece válida.",
    err_slot_taken: "Ese horario acaba de ser reservado por otra persona. Elige otra hora — la lista está actualizada.",
    err_generic_submit: "Algo salió mal y tu reserva no se guardó. Inténtalo de nuevo — si sigue pasando, avisa al anfitrión.",
    err_server: "El servidor tuvo un error inesperado. Inténtalo de nuevo en un momento.",
    booked_heading: "¡Reserva confirmada!",
    when_label: "Cuándo",
    host_label: "Anfitrión",
    you_label: "Tú",
    video_label: "Vídeo",
    conf_notes_label: "Notas",
    add_to_calendar: "Añadir al calendario (.ics)",
    confirm_email_note: "Un correo de confirmación llegará a {email} cuando el anfitrión active el correo.",
    reschedule_link: "Reprogramar",
    cancel_link: "Cancelar",
    back_to_host_page: "← Volver a la página de {host}",
    rescheduled_banner: "Tu cita ha sido reprogramada.",
    host_time_suffix: "hora del anfitrión",
    cancelled_title: "Reserva cancelada",
    cancelled_heading: "Esta reserva está cancelada",
    cancelled_body: "La reserva de {email} ha sido cancelada. El horario vuelve a estar disponible para otras personas.",
    back_to_booking: "← Volver a la página de reserva",
    link_rejected_title: "Enlace rechazado",
    rejected_expired_heading: "Este enlace ha caducado",
    rejected_expired_body: "Los enlaces de reprogramación y cancelación dejan de funcionar cuando la cita comienza. Reserva un nuevo horario si aún necesitas esta cita.",
    rejected_used_heading: "Este enlace ya se ha utilizado",
    rejected_used_body: "Cada enlace funciona solo una vez. Si necesitas cambiar o cancelar esta reserva, abre tu última página de confirmación.",
    rejected_wrong_heading: "Este enlace es para otra acción",
    rejected_wrong_body_prefix: "Este token se emitió para ",
    rejected_wrong_body_suffix: ", no para la acción solicitada. Abre tu última página de confirmación para obtener el enlace correcto.",
    action_reschedule_or_cancel: "reprogramar o cancelar",
    action_other: "la otra acción",
    not_found_title: "Página no encontrada",
    not_found_heading: "Página no encontrada",
    not_found_body: "No encontramos esa página de reserva. Es posible que el enlace esté desactualizado.",
    slow_down_title: "Un poco de calma",
    slow_down_heading: "Un poco de calma",
    slow_down_body: "Has enviado demasiadas solicitudes desde esta dirección. Inténtalo de nuevo en unos {n} segundos.",
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::public::{
        GENERIC_SUBMIT_COPY, RESCHEDULED_BANNER, SERVER_ERROR_COPY, SLOT_TAKEN_COPY,
    };

    /// Every field of every table must be non-empty — a missed field is a
    /// blank button, not a compile error.
    #[test]
    fn all_tables_are_complete() {
        for locale in Locale::ALL {
            let c = locale.public_copy();
            let fields: &[&str] = &[
                c.footer,
                c.book_time_with,
                c.meta_line,
                c.tz_prefix,
                c.tz_change,
                c.tz_aria,
                c.day_strip_aria,
                c.unreachable_banner,
                c.try_again,
                c.fully_booked_heading,
                c.fully_booked_body,
                c.no_availability_heading,
                c.hint_unreachable,
                c.hint_fully_booked,
                c.reason_day_blocked,
                c.reason_outside_hours,
                c.reason_min_notice,
                c.reason_booking_window,
                c.part_morning,
                c.part_afternoon,
                c.part_evening,
                c.details_heading,
                c.booked_echo_prefix,
                c.name_label,
                c.email_label,
                c.notes_label,
                c.attendees_label,
                c.attendees_helper,
                c.confirm_button,
                c.booking_progress,
                c.err_name_required,
                c.err_email_invalid,
                c.err_slot_taken,
                c.err_generic_submit,
                c.err_server,
                c.booked_heading,
                c.when_label,
                c.host_label,
                c.you_label,
                c.video_label,
                c.conf_notes_label,
                c.add_to_calendar,
                c.confirm_email_note,
                c.reschedule_link,
                c.cancel_link,
                c.back_to_host_page,
                c.rescheduled_banner,
                c.host_time_suffix,
                c.cancelled_title,
                c.cancelled_heading,
                c.cancelled_body,
                c.back_to_booking,
                c.link_rejected_title,
                c.rejected_expired_heading,
                c.rejected_expired_body,
                c.rejected_used_heading,
                c.rejected_used_body,
                c.rejected_wrong_heading,
                c.rejected_wrong_body_prefix,
                c.rejected_wrong_body_suffix,
                c.action_reschedule_or_cancel,
                c.action_other,
                c.not_found_title,
                c.not_found_heading,
                c.not_found_body,
                c.slow_down_title,
                c.slow_down_heading,
                c.slow_down_body,
            ];
            for (i, f) in fields.iter().enumerate() {
                assert!(!f.is_empty(), "locale {locale:?} field {i} is empty");
            }
        }
    }

    /// The English table must stay byte-identical to the legacy hardcoded
    /// constants — existing English renders and tests depend on it.
    #[test]
    fn english_matches_legacy_constants() {
        let en = Locale::En.public_copy();
        assert_eq!(en.err_slot_taken, SLOT_TAKEN_COPY);
        assert_eq!(en.err_generic_submit, GENERIC_SUBMIT_COPY);
        assert_eq!(en.err_server, SERVER_ERROR_COPY);
        assert_eq!(en.rescheduled_banner, RESCHEDULED_BANNER);
    }

    /// Strings injected into inline JS / hx-on attributes must not contain
    /// quotes or apostrophes (Askama HTML-escapes them and the browser
    /// decodes them back before JS parses the literal).
    #[test]
    fn js_injected_strings_are_quote_free() {
        for locale in Locale::ALL {
            let c = locale.public_copy();
            for s in [c.tz_prefix, c.booking_progress, c.confirm_button] {
                assert!(
                    !s.contains('\'') && !s.contains('"'),
                    "locale {locale:?} JS-injected string {s:?} contains a quote"
                );
            }
        }
    }

    #[test]
    fn fill_replaces_placeholders_only() {
        assert_eq!(
            fill("Book time with {host}", &[("host", "Test Host")]),
            "Book time with Test Host"
        );
        assert_eq!(
            fill(
                "{duration} min · with {host}",
                &[("duration", "30"), ("host", "H")]
            ),
            "30 min · with H"
        );
        // Unknown markers pass through untouched.
        assert_eq!(fill("a {x} b", &[("y", "z")]), "a {x} b");
        // A value containing marker-like text is inserted verbatim.
        assert_eq!(fill("{host}", &[("host", "{day}")]), "{day}");
        assert_eq!(
            fill("{host} {day}", &[("host", "{day}"), ("day", "Monday")]),
            "{day} Monday"
        );
    }

    #[test]
    fn day_labels_are_localized() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // a Monday
        assert_eq!(format_day_label(Locale::En, day), "Mon 7 Dec");
        assert_eq!(format_day_label(Locale::Fr, day), "lun. 7 déc.");
        assert_eq!(format_day_label(Locale::De, day), "Mo 7 Dez.");
        assert_eq!(format_day_label(Locale::Es, day), "lun. 7 dic.");
        assert_eq!(format_day_label_year(Locale::En, day), "Mon 7 Dec 2026");
        assert_eq!(format_day_label_year(Locale::Fr, day), "lun. 7 déc. 2026");
        // Sunday 2026-12-06 — the walking-skeleton weekend chip.
        let sun = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        assert_eq!(format_day_label(Locale::En, sun), "Sun 6 Dec");
        assert_eq!(format_day_label(Locale::Fr, sun), "dim. 6 déc.");
    }

    #[test]
    fn tables_differ_across_locales() {
        // Guard against a copy-paste table duplication.
        assert_ne!(
            Locale::Fr.public_copy().confirm_button,
            Locale::En.public_copy().confirm_button
        );
        assert_ne!(
            Locale::De.public_copy().booked_heading,
            Locale::Es.public_copy().booked_heading
        );
    }
}
