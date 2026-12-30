mod common;
use askama::Template as _;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookie::http::admin::smtp::SmtpView;
use bookie::i18n::Locale;
use common::*;
use tower::ServiceExt;

#[tokio::test]
async fn login_and_admin_navigation_follow_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    for (lang, login, navigation, logout) in [
        ("en", "Host login", "Dashboard", "Log out"),
        ("fr", "Connexion hôte", "Tableau de bord", "Se déconnecter"),
        ("de", "Host-Anmeldung", "Übersicht", "Abmelden"),
        ("es", "Acceso del anfitrión", "Panel", "Cerrar sesión"),
    ] {
        let cookie = format!("{session}; bookie_lang={lang}");
        let signin = admin_request(&app, "GET", "/admin/login", None, Some(&cookie)).await;
        assert_eq!(signin.status, StatusCode::OK);
        assert!(signin.body.contains(login), "login {lang}");
        let page = admin_request(&app, "GET", "/admin", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "authenticated {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        assert!(page.body.contains(navigation), "navigation {lang}");
        assert!(page.body.contains(logout), "logout {lang}");
    }
}

/// Branding page (admin/branding.html): every static string renders from the
/// per-locale AdminCopy table, while routes, the CSRF field, form attributes
/// and the radio values stay untranslated.
#[tokio::test]
async fn branding_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    // Assertion strings avoid apostrophes/quotes: Askama HTML-escapes them
    // (&#39; / &quot;), so raw copy with those characters would not match.
    for (lang, heading, no_logo, upload, save_position, left, right) in [
        (
            "en",
            "Branding",
            "No logo uploaded",
            "Upload logo",
            "Save position",
            "Left",
            "Right",
        ),
        (
            "fr",
            "Image de marque",
            "Aucun logo téléversé",
            "Téléverser le logo",
            "Enregistrer la position",
            "Gauche",
            "Droite",
        ),
        (
            "de",
            "Branding",
            "Kein Logo hochgeladen",
            "Logo hochladen",
            "Position speichern",
            "Links",
            "Rechts",
        ),
        (
            "es",
            "Marca",
            "No se ha subido ningún logotipo",
            "Subir logotipo",
            "Guardar posición",
            "Izquierda",
            "Derecha",
        ),
    ] {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", "/admin/branding", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "branding {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        assert!(
            page.body.contains(&format!("<h1>{heading}</h1>")),
            "heading {lang}"
        );
        assert!(page.body.contains(no_logo), "empty state {lang}");
        assert!(
            page.body.contains(&format!(">{upload}</button>")),
            "upload button {lang}"
        );
        assert!(
            page.body.contains(&format!(">{save_position}</button>")),
            "position button {lang}"
        );
        assert!(
            page.body.contains(&format!("> {left}</label>")),
            "left radio label {lang}"
        );
        assert!(
            page.body.contains(&format!("> {right}</label>")),
            "right radio label {lang}"
        );
        // Untranslated contract: routes, CSRF field, form attributes and
        // radio values are identical in every locale.
        assert!(page.body.contains("action=\"/admin/branding/logo\""));
        assert!(!page.body.contains("action=\"/admin/branding/logo/delete\""));
        assert!(page.body.contains("action=\"/admin/branding/name\""));
        assert!(page.body.contains("action=\"/admin/branding/position\""));
        assert!(page.body.contains("name=\"csrf\""));
        assert!(page.body.contains("name=\"site_name\""));
        assert!(page.body.contains("enctype=\"multipart/form-data\""));
        assert!(
            page.body
                .contains("accept=\"image/png,image/jpeg,image/webp\"")
        );
        assert!(page.body.contains("value=\"left\""));
        assert!(page.body.contains("value=\"right\""));
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            assert!(!page.body.contains("Upload logo"), "no EN leak {lang}");
            assert!(!page.body.contains("Save position"), "no EN leak {lang}");
            assert!(!page.body.contains("No logo uploaded"), "no EN leak {lang}");
        }
    }
}

#[tokio::test]
async fn unknown_language_falls_back_to_english() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);
    let page = admin_request(&app, "GET", "/admin/login", None, Some("bookie_lang=xx")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<html lang=\"en\""));
    assert!(page.body.contains("Host login"));
}

/// Email templates page (admin/templates.html): every fixed interface
/// string renders from the per-locale AdminCopy table, while routes, the
/// CSRF/confirm fields, form attributes, kind labels, placeholder tokens
/// and template bodies (host content) stay untranslated.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn templates_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // One valid customization (shows the delete zone; its body must pass
    // through untranslated) and one invalid row (shows the invalid notice).
    sqlx::query("INSERT INTO email_templates (kind, body) VALUES ('confirmation', ?)")
        .bind("<p>CUSTOM {{ attendee_name }}</p>")
        .execute(store.pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO email_templates (kind, body) VALUES ('reminder_24h', '{{ bogus }}')")
        .execute(store.pool())
        .await
        .unwrap();
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    #[allow(clippy::type_complexity)]
    let cases: [(
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
    ); 4] = [
        (
            "en",
            "Email templates",
            "Nothing is overwritten until you save",
            "This template has invalid placeholders",
            "Default loaded into the editor",
            "Save template",
            "Load default into editor",
            "Embedded default template",
            "HTML override",
            "Default source (read-only)",
            "Delete this custom template?",
            "Yes, delete",
        ),
        (
            "fr",
            "Modèles d&#39;e-mail",
            "Rien n&#39;est écrasé tant que vous n&#39;enregistrez pas",
            "Ce modèle contient des variables invalides",
            "Valeur par défaut chargée dans l&#39;éditeur",
            "Enregistrer le modèle",
            "Charger la valeur par défaut dans l&#39;éditeur",
            "Modèle par défaut intégré",
            "Remplacement HTML",
            "Source par défaut (lecture seule)",
            "Supprimer ce modèle personnalisé ?",
            "Oui, supprimer",
        ),
        (
            "de",
            "E-Mail-Vorlagen",
            "Es wird nichts überschrieben, bis Sie speichern",
            "Diese Vorlage enthält ungültige Platzhalter",
            "Standard in den Editor geladen",
            "Vorlage speichern",
            "Standard in den Editor laden",
            "Eingebettete Standardvorlage",
            "HTML-Überschreibung",
            "Standard-Quelltext (schreibgeschützt)",
            "Diese individuelle Vorlage löschen?",
            "Ja, löschen",
        ),
        (
            "es",
            "Plantillas de correo",
            "No se sobrescribe nada hasta que guardes",
            "Esta plantilla tiene marcadores no válidos",
            "Valor predeterminado cargado en el editor",
            "Guardar plantilla",
            "Cargar el valor predeterminado en el editor",
            "Plantilla predeterminada integrada",
            "Sustitución HTML",
            "Fuente predeterminada (solo lectura)",
            "¿Eliminar esta plantilla personalizada?",
            "Sí, eliminar",
        ),
    ];
    for (
        lang,
        heading,
        lede_tail,
        invalid,
        prefilled,
        save,
        use_default,
        summary,
        body_label,
        default_label,
        delete_confirm,
        delete_submit,
    ) in cases
    {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", "/admin/templates", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "templates {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        assert!(
            page.body.contains(&format!("<h1>{heading}</h1>")),
            "heading {lang}"
        );
        assert!(page.body.contains(lede_tail), "lede {lang}");
        assert!(page.body.contains(invalid), "invalid notice {lang}");
        assert!(
            page.body.contains(&format!(">{save}</button>")),
            "save button {lang}"
        );
        assert!(page.body.contains(use_default), "use-default link {lang}");
        assert!(page.body.contains(summary), "default summary {lang}");
        assert!(page.body.contains(body_label), "body label {lang}");
        assert!(page.body.contains(default_label), "default label {lang}");
        assert!(page.body.contains(delete_confirm), "delete confirm {lang}");
        assert!(
            page.body.contains(&format!(">{delete_submit}</button>")),
            "delete submit {lang}"
        );
        // The prefill notice renders on the use-default GET.
        let prefilled_page = admin_request(
            &app,
            "GET",
            "/admin/templates/confirmation/use-default",
            None,
            Some(&cookie),
        )
        .await;
        assert_eq!(prefilled_page.status, StatusCode::OK, "prefill {lang}");
        assert!(
            prefilled_page.body.contains(prefilled),
            "prefill notice {lang}"
        );
        // Untranslated contract: routes, CSRF/confirm fields, kind labels,
        // placeholder tokens and the stored custom body are identical in
        // every locale.
        assert!(
            page.body
                .contains("action=\"/admin/templates/confirmation/edit\"")
        );
        assert!(
            page.body
                .contains("action=\"/admin/templates/confirmation/delete\"")
        );
        assert!(
            page.body
                .contains("href=\"/admin/templates/confirmation/use-default\"")
        );
        assert!(page.body.contains("name=\"csrf\""));
        assert!(page.body.contains("name=\"body\""));
        assert!(page.body.contains("name=\"confirm\""));
        assert!(page.body.contains("value=\"yes\""));
        assert!(page.body.contains("readonly"));
        assert!(page.body.contains(">Confirmation</h2>"));
        assert!(page.body.contains(">Reminder 24 hours</h2>"));
        assert!(page.body.contains("{{ attendee_name }}"));
        assert!(page.body.contains("CUSTOM {{ attendee_name }}"));
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            assert!(!page.body.contains("Save template"), "no EN leak {lang}");
            assert!(
                !page.body.contains("Load default into editor"),
                "no EN leak {lang}"
            );
            assert!(
                !page.body.contains("Embedded default template"),
                "no EN leak {lang}"
            );
            assert!(!page.body.contains("HTML override"), "no EN leak {lang}");
        }
    }
}

/// Dashboard page (admin/dashboard.html): every fixed string — title,
/// heading, lede, contents-nav aria-label, all seven link labels and their
/// descriptions — renders from the per-locale AdminCopy table, while the
/// seven hrefs and the CSRF field stay untranslated.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn dashboard_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    #[allow(clippy::type_complexity)]
    let cases: [(
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
    ); 4] = [
        (
            "en",
            "Host dashboard · Bookie",
            "Host dashboard",
            "Everything that shapes what visitors can book",
            "Workspace sections",
            "Event types",
            "What visitors can book: duration",
            "Availability",
            "Weekly hours and one-off date overrides",
            "Calendars",
            "The CalDAV connections Bookie reads busy time",
            "SMTP delivery",
            "The outgoing mail account, delivery verification",
            "Email templates",
            "Confirmation, reminder and cancellation emails",
            "Bookings",
            "Every booking with its status and calendar sync state",
            "Availability troubleshooter",
            "Read-only check that explains why a slot",
        ),
        (
            "fr",
            "Tableau de bord hôte · Bookie",
            "Tableau de bord hôte",
            "Tout ce qui détermine ce que les visiteurs peuvent réserver",
            "Sections de l&#39;espace de travail",
            "Types d&#39;événement",
            "durée, incrément de créneau, tampons",
            "Disponibilités",
            "Horaires hebdomadaires et exceptions ponctuelles",
            "Calendriers",
            "Les connexions CalDAV depuis lesquelles Bookie lit",
            "Envoi SMTP",
            "Le compte d&#39;envoi, la vérification d&#39;envoi",
            "Modèles d&#39;e-mail",
            "E-mails de confirmation, de rappel et d&#39;annulation",
            "Réservations",
            "Chaque réservation avec son statut",
            "Diagnostic des disponibilités",
            "Vérification en lecture seule qui explique",
        ),
        (
            "de",
            "Host-Dashboard · Bookie",
            "Host-Dashboard",
            "Alles, was bestimmt, was Besucher buchen können",
            "Arbeitsbereich-Bereiche",
            "Termintypen",
            "Was Besucher buchen können: Dauer",
            "Verfügbarkeit",
            "Wöchentliche Zeiten und einmalige Datumsüberschreibungen",
            "Kalender",
            "Die CalDAV-Verbindungen, aus denen Bookie Belegungszeiten liest",
            "SMTP-Versand",
            "Das ausgehende Mailkonto, die Versandprüfung",
            "E-Mail-Vorlagen",
            "Bestätigungs-, Erinnerungs- und Stornierungs-E-Mails",
            "Buchungen",
            "Jede Buchung mit ihrem Status",
            "Verfügbarkeits-Fehlersuche",
            "Schreibgeschützte Prüfung, die erklärt",
        ),
        (
            "es",
            "Panel del anfitrión · Bookie",
            "Panel del anfitrión",
            "Todo lo que determina lo que los visitantes pueden reservar",
            "Secciones del espacio de trabajo",
            "Tipos de evento",
            "Lo que los visitantes pueden reservar: duración",
            "Disponibilidad",
            "Horarios semanales y excepciones de fecha únicas",
            "Calendarios",
            "Las conexiones CalDAV de las que Bookie lee",
            "Envío SMTP",
            "La cuenta de salida, la verificación de entrega",
            "Plantillas de correo",
            "Correos de confirmación, recordatorio y cancelación",
            "Reservas",
            "Cada reserva con su estado",
            "Solucionador de disponibilidad",
            "Comprobación de solo lectura que explica",
        ),
    ];
    for (
        lang,
        title,
        heading,
        lede,
        nav_aria,
        et_link,
        et_desc,
        av_link,
        av_desc,
        cal_link,
        cal_desc,
        smtp_link,
        smtp_desc,
        tpl_link,
        tpl_desc,
        bk_link,
        bk_desc,
        ts_link,
        ts_desc,
    ) in cases
    {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", "/admin", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "dashboard {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        assert!(
            page.body.contains(&format!("<title>{title}</title>")),
            "title {lang}"
        );
        assert!(
            page.body.contains(&format!("<h1>{heading}</h1>")),
            "heading {lang}"
        );
        assert!(page.body.contains(lede), "lede {lang}");
        assert!(
            page.body.contains(&format!("aria-label=\"{nav_aria}\"")),
            "nav aria {lang}"
        );
        assert!(
            page.body.contains(&format!(">{et_link}</a>")),
            "event types link {lang}"
        );
        assert!(page.body.contains(et_desc), "event types desc {lang}");
        assert!(
            page.body.contains(&format!(">{av_link}</a>")),
            "availability link {lang}"
        );
        assert!(page.body.contains(av_desc), "availability desc {lang}");
        assert!(
            page.body.contains(&format!(">{cal_link}</a>")),
            "calendars link {lang}"
        );
        assert!(page.body.contains(cal_desc), "calendars desc {lang}");
        assert!(
            page.body.contains(&format!(">{smtp_link}</a>")),
            "SMTP link {lang}"
        );
        assert!(page.body.contains(smtp_desc), "SMTP desc {lang}");
        assert!(
            page.body.contains(&format!(">{tpl_link}</a>")),
            "templates link {lang}"
        );
        assert!(page.body.contains(tpl_desc), "templates desc {lang}");
        assert!(
            page.body.contains(&format!(">{bk_link}</a>")),
            "bookings link {lang}"
        );
        assert!(page.body.contains(bk_desc), "bookings desc {lang}");
        assert!(
            page.body.contains(&format!(">{ts_link}</a>")),
            "troubleshoot link {lang}"
        );
        assert!(page.body.contains(ts_desc), "troubleshoot desc {lang}");
        // Untranslated contract: all seven hrefs and the CSRF field are
        // identical in every locale.
        for href in [
            "/admin/event_types",
            "/admin/availability",
            "/admin/calendars",
            "/admin/smtp",
            "/admin/templates",
            "/admin/bookings",
            "/admin/troubleshoot",
        ] {
            assert!(
                page.body.contains(&format!("href=\"{href}\"")),
                "href {href} {lang}"
            );
        }
        assert!(page.body.contains("name=\"csrf\""));
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            assert!(
                !page.body.contains("Everything that shapes"),
                "no EN leak {lang}"
            );
            assert!(
                !page.body.contains("Workspace sections"),
                "no EN leak {lang}"
            );
            assert!(
                !page.body.contains("Availability troubleshooter"),
                "no EN leak {lang}"
            );
            assert!(!page.body.contains("Read-only check"), "no EN leak {lang}");
        }
    }
}

/// Build the exact phase-8 SMTP view contract with synthetic, non-secret
/// values. This intentionally names the backend type: the test target cannot
/// compile until task 08-05 exposes `http::admin::smtp::SmtpView` with public
/// fields and `#[template(path = "admin/smtp.html")]`.
fn smtp_view(locale: Locale, configured: bool) -> SmtpView {
    let t = locale.admin_copy();
    SmtpView {
        accent_css: String::new(),
        csrf_token: "synthetic-csrf".to_string(),
        nav_active: "smtp",
        t,
        host: if configured {
            "smtp.example.test".to_string()
        } else {
            String::new()
        },
        port: "587".to_string(),
        sender: if configured {
            "bookie@example.test".to_string()
        } else {
            String::new()
        },
        username: if configured {
            "mailer@example.test".to_string()
        } else {
            String::new()
        },
        has_password: configured,
        allow_private: configured,
        configured,
        import_status: if configured {
            t.smtp_status_import_existing
        } else {
            t.smtp_status_import_empty
        }
        .to_string(),
        runtime_status: if configured {
            t.smtp_status_runtime_verified
        } else {
            t.smtp_status_runtime_unconfigured
        }
        .to_string(),
        updated_at: if configured {
            "2026-12-29 23:13:25 UTC".to_string()
        } else {
            t.smtp_status_updated_never.to_string()
        },
        error: None,
        notice: configured.then(|| t.smtp_notice_test_save_success.to_string()),
    }
}

/// Askama-escaped copy assertion without duplicating escape notation in every
/// expected literal. The HTTP middleware separately rewrites `<html lang>`;
/// these direct renders pin the template/catalogue contract itself.
fn assert_smtp_copy(html: &str, what: &str, copy: &str) {
    let escaped = copy
        .replace('&', "&amp;")
        .replace('<', "&#60;")
        .replace('>', "&#62;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    assert!(html.contains(&escaped), "{what}: missing {copy:?}");
}

#[test]
fn smtp_page_copy_follows_locale_with_view_contract() {
    let cases: [(Locale, [(&str, &str); 17]); 4] = [
        (
            Locale::En,
            [
                ("title", "SMTP settings · Bookie admin"),
                ("heading", "SMTP delivery"),
                ("status heading", "Configuration status"),
                ("form heading", "Outgoing account"),
                ("host label", "SMTP host"),
                ("sender label", "From address"),
                ("username label", "Username"),
                ("password label", "Password"),
                ("private label", "Allow approved private networks"),
                ("submit", "Test and save"),
                ("danger heading", "Dangerous actions"),
                ("clear-auth submit", "Yes, remove authentication"),
                ("clear submit", "Yes, delete SMTP configuration"),
                (
                    "notice",
                    "The test email was accepted and the tested SMTP account is now active.",
                ),
                (
                    "import status",
                    "Existing dashboard settings were preserved; legacy values were not imported.",
                ),
                (
                    "runtime status",
                    "The latest admin test succeeded. Later delivery failures follow the normal retry policy.",
                ),
                (
                    "stored password",
                    "A password is stored. Its value is never displayed.",
                ),
            ],
        ),
        (
            Locale::Fr,
            [
                ("title", "Configuration SMTP · Admin Bookie"),
                ("heading", "Envoi SMTP"),
                ("status heading", "État de la configuration"),
                ("form heading", "Compte sortant"),
                ("host label", "Hôte SMTP"),
                ("sender label", "Adresse de l'expéditeur"),
                ("username label", "Nom d'utilisateur"),
                ("password label", "Mot de passe"),
                ("private label", "Autoriser les réseaux privés approuvés"),
                ("submit", "Tester et enregistrer"),
                ("danger heading", "Actions dangereuses"),
                ("clear-auth submit", "Oui, supprimer l'authentification"),
                ("clear submit", "Oui, supprimer la configuration SMTP"),
                (
                    "notice",
                    "L'e-mail de test a été accepté et le compte SMTP testé est maintenant actif.",
                ),
                (
                    "import status",
                    "Les paramètres existants du tableau de bord ont été conservés ; les valeurs historiques n'ont pas été importées.",
                ),
                (
                    "runtime status",
                    "Le dernier test admin a réussi. Les futurs échecs d'envoi suivent la politique de nouvelle tentative normale.",
                ),
                (
                    "stored password",
                    "Un mot de passe est enregistré. Sa valeur n'est jamais affichée.",
                ),
            ],
        ),
        (
            Locale::De,
            [
                ("title", "SMTP-Einstellungen · Bookie Admin"),
                ("heading", "SMTP-Versand"),
                ("status heading", "Konfigurationsstatus"),
                ("form heading", "Ausgehendes Konto"),
                ("host label", "SMTP-Host"),
                ("sender label", "Absenderadresse"),
                ("username label", "Benutzername"),
                ("password label", "Passwort"),
                ("private label", "Zugelassene private Netzwerke erlauben"),
                ("submit", "Testen und speichern"),
                ("danger heading", "Gefährliche Aktionen"),
                ("clear-auth submit", "Ja, Authentifizierung entfernen"),
                ("clear submit", "Ja, SMTP-Konfiguration löschen"),
                (
                    "notice",
                    "Die Test-E-Mail wurde angenommen und das getestete SMTP-Konto ist jetzt aktiv.",
                ),
                (
                    "import status",
                    "Vorhandene Dashboard-Einstellungen wurden behalten; Legacy-Werte wurden nicht importiert.",
                ),
                (
                    "runtime status",
                    "Der letzte Admin-Test war erfolgreich. Spätere Versandfehler folgen der normalen Wiederholungsrichtlinie.",
                ),
                (
                    "stored password",
                    "Ein Passwort ist gespeichert. Sein Wert wird niemals angezeigt.",
                ),
            ],
        ),
        (
            Locale::Es,
            [
                ("title", "Configuración SMTP · Administración de Bookie"),
                ("heading", "Envío SMTP"),
                ("status heading", "Estado de la configuración"),
                ("form heading", "Cuenta saliente"),
                ("host label", "Host SMTP"),
                ("sender label", "Dirección del remitente"),
                ("username label", "Nombre de usuario"),
                ("password label", "Contraseña"),
                ("private label", "Permitir redes privadas aprobadas"),
                ("submit", "Probar y guardar"),
                ("danger heading", "Acciones peligrosas"),
                ("clear-auth submit", "Sí, eliminar la autenticación"),
                ("clear submit", "Sí, eliminar la configuración SMTP"),
                (
                    "notice",
                    "El correo de prueba fue aceptado y la cuenta SMTP probada ya está activa.",
                ),
                (
                    "import status",
                    "Se conservó la configuración actual del panel; los valores heredados no se importaron.",
                ),
                (
                    "runtime status",
                    "La última prueba del administrador tuvo éxito. Los fallos de entrega posteriores siguen la política normal de reintento.",
                ),
                (
                    "stored password",
                    "Hay una contraseña guardada. Su valor nunca se muestra.",
                ),
            ],
        ),
    ];

    for (locale, expected) in cases {
        let html = smtp_view(locale, true)
            .render()
            .expect("configured SMTP render");
        for (what, copy) in expected {
            assert_smtp_copy(&html, what, copy);
        }
        assert!(
            html.contains("2026-12-29 23:13:25 UTC"),
            "updated_at passthrough"
        );
        assert!(html.contains("smtp.example.test"), "host passthrough");
        assert!(html.contains("bookie@example.test"), "sender passthrough");
        assert!(html.contains("mailer@example.test"), "username passthrough");

        let empty = smtp_view(locale, false)
            .render()
            .expect("empty SMTP render");
        let empty_copy = match locale {
            Locale::En => "No SMTP account is configured.",
            Locale::Fr => "Aucun compte SMTP n'est configuré.",
            Locale::De => "Es ist kein SMTP-Konto konfiguriert.",
            Locale::Es => "No hay ninguna cuenta SMTP configurada.",
        };
        assert_smtp_copy(&empty, "empty state", empty_copy);
        assert!(empty.contains("class=\"admin-empty\""));
        let t = locale.admin_copy();
        assert_smtp_copy(
            &empty,
            "runtime empty status",
            t.smtp_status_runtime_unconfigured,
        );
        assert_smtp_copy(&empty, "updated empty status", t.smtp_status_updated_never);
        assert_smtp_copy(&empty, "no stored password", t.smtp_password_not_stored);
    }
}

#[test]
fn smtp_form_contract_preserves_secret_and_conditional_danger_zones() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/templates/admin/smtp.html"
    ))
    .expect("SMTP template source");
    assert!(!source.contains("password_bytes"));
    assert!(!source.contains("value=\"{{ password"));
    assert!(!source.contains("value='{{ password"));

    for locale in Locale::ALL {
        let html = smtp_view(locale, true)
            .render()
            .expect("configured SMTP render");
        for action in [
            "/admin/smtp/test-save",
            "/admin/smtp/clear-auth",
            "/admin/smtp/clear",
        ] {
            assert!(
                html.contains(&format!("method=\"post\" action=\"{action}\"")),
                "POST action {action} {:?}",
                locale.code()
            );
        }
        for name in [
            "csrf",
            "host",
            "port",
            "sender",
            "username",
            "password",
            "allow_private",
            "confirm",
        ] {
            assert!(html.contains(&format!("name=\"{name}\"")), "field {name}");
        }
        assert!(html.contains("value=\"synthetic-csrf\""));
        assert!(html.contains("name=\"confirm\" value=\"yes\""));
        assert!(html.contains("name=\"allow_private\" value=\"1\" checked"));
        assert_eq!(
            html.matches("href=\"/admin/smtp\" aria-current=\"page\"")
                .count(),
            2
        );
        assert!(!html.contains("onclick"));
        assert!(!html.contains("onsubmit"));

        let password_start = html
            .find("<input id=\"smtp-password\"")
            .expect("password input");
        let password_end = html[password_start..]
            .find('>')
            .map(|offset| password_start + offset + 1)
            .expect("password input end");
        let password_input = &html[password_start..password_end];
        assert!(password_input.contains("type=\"password\""));
        assert!(password_input.contains("name=\"password\""));
        assert!(
            !password_input.contains("value="),
            "password must never be prefilled"
        );

        let empty = smtp_view(locale, false)
            .render()
            .expect("empty SMTP render");
        assert!(empty.contains("action=\"/admin/smtp/test-save\""));
        assert!(!empty.contains("action=\"/admin/smtp/clear-auth\""));
        assert!(!empty.contains("action=\"/admin/smtp/clear\""));
        assert!(!empty.contains("id=\"smtp-danger-title\""));
        assert!(!empty.contains("name=\"confirm\""));
    }
}

#[test]
fn smtp_handler_error_and_notice_are_localized_and_escaped() {
    for locale in Locale::ALL {
        let t = locale.admin_copy();
        let mut view = smtp_view(locale, true);
        view.error = Some(t.smtp_error_outcome_unknown.to_string());
        view.notice = None;
        let html = view.render().expect("SMTP error render");
        assert!(html.contains("class=\"admin-alert admin-alert-error\" role=\"alert\""));
        assert_smtp_copy(
            &html,
            "sanitized handler error",
            t.smtp_error_outcome_unknown,
        );

        let expected_error = match locale {
            Locale::En => "The test outcome is unknown",
            Locale::Fr => "Le résultat du test est inconnu",
            Locale::De => "Das Testergebnis ist unbekannt",
            Locale::Es => "El resultado de la prueba es desconocido",
        };
        assert_smtp_copy(&html, "locale-pinned error", expected_error);

        view.error = Some("<b>synthetic-markup</b>".to_string());
        let escaped = view.render().expect("SMTP escaped error render");
        assert!(
            escaped.contains("&#60;b&#62;synthetic-markup&#60;/b&#62;"),
            "Askama must escape handler-provided markup"
        );
        assert!(!escaped.contains("<b>synthetic-markup</b>"));

        view.error = None;
        view.notice = Some(t.smtp_notice_clear_auth_success.to_string());
        let notice = view.render().expect("SMTP notice render");
        assert!(notice.contains("class=\"admin-alert admin-alert-notice\" role=\"status\""));
        assert_smtp_copy(
            &notice,
            "sanitized handler notice",
            t.smtp_notice_clear_auth_success,
        );
    }
}

/// Event types page (admin/event_types.html): every fixed interface
/// string — block title, headings, lede, fieldset legends, field labels,
/// video-mode option labels and both submit buttons — renders from the
/// per-locale AdminCopy table, while routes, the CSRF field, form field
/// names, option *values*, brand labels (Jitsi, kMeet) and host-entered
/// event type content (title, slug, description) stay untranslated.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn event_types_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // The seeded config carries one event type (slug "30min"): the list
    // panel renders one row and one edit form.
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    let cases: [(&str, [(&str, &str); 26]); 4] = [
        (
            "en",
            [
                ("title", "<title>Event types · Bookie admin</title>"),
                ("heading", "<h1>Event types</h1>"),
                (
                    "lede",
                    "Event types define what visitors can book and the rules each booking follows.",
                ),
                (
                    "list heading",
                    "id=\"et-list-title\">Current event types</h2>",
                ),
                ("new heading", "id=\"et-new-title\">New event type</h2>"),
                ("edit heading", "id=\"et-edit-title\">Edit event types</h2>"),
                ("basics legend", "<legend>Basics</legend>"),
                ("scheduling legend", "<legend>Scheduling rules</legend>"),
                ("video legend", "<legend>Video</legend>"),
                ("slug label", ">Slug</label>"),
                ("title label", ">Title</label>"),
                ("description label", ">Description</label>"),
                ("duration label", ">Duration (minutes)</label>"),
                ("increment label", ">Slot increment (minutes)</label>"),
                ("buffer before label", ">Buffer before (minutes)</label>"),
                ("buffer after label", ">Buffer after (minutes)</label>"),
                ("notice label", ">Minimum notice (minutes)</label>"),
                ("window label", ">Booking window (days)</label>"),
                ("video mode label", ">Video mode</label>"),
                ("none option", ">None</option>"),
                ("custom option", ">Custom URL</option>"),
                ("jitsi host label", ">Jitsi host</label>"),
                ("video template label", ">Video URL template</label>"),
                ("create button", ">Create event type</button>"),
                ("save button", ">Save event type</button>"),
                ("min unit", "30 min"),
            ],
        ),
        (
            "fr",
            [
                (
                    "title",
                    "<title>Types d&#39;événement · Admin Bookie</title>",
                ),
                ("heading", "<h1>Types d&#39;événement</h1>"),
                (
                    "lede",
                    "ce que les visiteurs peuvent réserver et les règles que suit chaque réservation.",
                ),
                (
                    "list heading",
                    "id=\"et-list-title\">Types d&#39;événement actuels</h2>",
                ),
                (
                    "new heading",
                    "id=\"et-new-title\">Nouveau type d&#39;événement</h2>",
                ),
                (
                    "edit heading",
                    "id=\"et-edit-title\">Modifier les types d&#39;événement</h2>",
                ),
                ("basics legend", "<legend>Informations de base</legend>"),
                (
                    "scheduling legend",
                    "<legend>Règles de planification</legend>",
                ),
                ("video legend", "<legend>Vidéo</legend>"),
                ("slug label", ">Slug</label>"),
                ("title label", ">Titre</label>"),
                ("description label", ">Description</label>"),
                ("duration label", ">Durée (minutes)</label>"),
                ("increment label", ">Incrément de créneau (minutes)</label>"),
                ("buffer before label", ">Tampon avant (minutes)</label>"),
                ("buffer after label", ">Tampon après (minutes)</label>"),
                ("notice label", ">Préavis minimum (minutes)</label>"),
                ("window label", ">Fenêtre de réservation (jours)</label>"),
                ("video mode label", ">Mode vidéo</label>"),
                ("none option", ">Aucun</option>"),
                ("custom option", ">URL personnalisée</option>"),
                ("jitsi host label", ">Hôte Jitsi</label>"),
                ("video template label", ">Modèle d&#39;URL vidéo</label>"),
                ("create button", ">Créer le type d&#39;événement</button>"),
                (
                    "save button",
                    ">Enregistrer le type d&#39;événement</button>",
                ),
                ("min unit", "30 min"),
            ],
        ),
        (
            "de",
            [
                ("title", "<title>Termintypen · Bookie Admin</title>"),
                ("heading", "<h1>Termintypen</h1>"),
                (
                    "lede",
                    "was Besucher buchen können und nach welchen Regeln jede Buchung abläuft.",
                ),
                (
                    "list heading",
                    "id=\"et-list-title\">Aktuelle Termintypen</h2>",
                ),
                ("new heading", "id=\"et-new-title\">Neuer Termintyp</h2>"),
                (
                    "edit heading",
                    "id=\"et-edit-title\">Termintypen bearbeiten</h2>",
                ),
                ("basics legend", "<legend>Grundlagen</legend>"),
                ("scheduling legend", "<legend>Planungsregeln</legend>"),
                ("video legend", "<legend>Video</legend>"),
                ("slug label", ">Slug</label>"),
                ("title label", ">Titel</label>"),
                ("description label", ">Beschreibung</label>"),
                ("duration label", ">Dauer (Minuten)</label>"),
                ("increment label", ">Slot-Inkrement (Minuten)</label>"),
                ("buffer before label", ">Puffer davor (Minuten)</label>"),
                ("buffer after label", ">Puffer danach (Minuten)</label>"),
                ("notice label", ">Mindestvorlaufzeit (Minuten)</label>"),
                ("window label", ">Buchungsfenster (Tage)</label>"),
                ("video mode label", ">Video-Modus</label>"),
                ("none option", ">Keiner</option>"),
                ("custom option", ">Benutzerdefinierte URL</option>"),
                ("jitsi host label", ">Jitsi-Host</label>"),
                ("video template label", ">Video-URL-Vorlage</label>"),
                ("create button", ">Termintyp erstellen</button>"),
                ("save button", ">Termintyp speichern</button>"),
                ("min unit", "30 Min."),
            ],
        ),
        (
            "es",
            [
                (
                    "title",
                    "<title>Tipos de evento · Administración de Bookie</title>",
                ),
                ("heading", "<h1>Tipos de evento</h1>"),
                (
                    "lede",
                    "lo que los visitantes pueden reservar y las reglas que sigue cada reserva.",
                ),
                (
                    "list heading",
                    "id=\"et-list-title\">Tipos de evento actuales</h2>",
                ),
                (
                    "new heading",
                    "id=\"et-new-title\">Nuevo tipo de evento</h2>",
                ),
                (
                    "edit heading",
                    "id=\"et-edit-title\">Editar tipos de evento</h2>",
                ),
                ("basics legend", "<legend>Datos básicos</legend>"),
                (
                    "scheduling legend",
                    "<legend>Reglas de programación</legend>",
                ),
                ("video legend", "<legend>Video</legend>"),
                ("slug label", ">Slug</label>"),
                ("title label", ">Título</label>"),
                ("description label", ">Descripción</label>"),
                ("duration label", ">Duración (minutos)</label>"),
                ("increment label", ">Incremento de franja (minutos)</label>"),
                ("buffer before label", ">Margen antes (minutos)</label>"),
                ("buffer after label", ">Margen después (minutos)</label>"),
                ("notice label", ">Aviso mínimo (minutos)</label>"),
                ("window label", ">Ventana de reserva (días)</label>"),
                ("video mode label", ">Modo de video</label>"),
                ("none option", ">Ninguno</option>"),
                ("custom option", ">URL personalizada</option>"),
                ("jitsi host label", ">Host de Jitsi</label>"),
                ("video template label", ">Plantilla de URL de video</label>"),
                ("create button", ">Crear tipo de evento</button>"),
                ("save button", ">Guardar tipo de evento</button>"),
                ("min unit", "30 min"),
            ],
        ),
    ];
    for (lang, expected) in cases {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", "/admin/event_types", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "event types {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        for (what, literal) in expected {
            assert!(
                page.body.contains(literal),
                "{what} {lang}: missing {literal:?}"
            );
        }
        // Untranslated contract: routes, CSRF field, form field names,
        // option values, brand labels and host-entered content are
        // identical in every locale.
        assert!(page.body.contains("action=\"/admin/event_types\""));
        assert!(
            page.body
                .contains(&format!("action=\"/admin/event_types/{event_id}/edit\""))
        );
        for name in [
            "csrf",
            "slug",
            "title",
            "description",
            "duration_min",
            "slot_increment_min",
            "buffer_before_min",
            "buffer_after_min",
            "min_notice_min",
            "booking_window_days",
            "video_mode",
            "jitsi_host",
            "video_url_template",
        ] {
            assert!(
                page.body.contains(&format!("name=\"{name}\"")),
                "field {name} {lang}"
            );
        }
        for value in ["none", "jitsi", "custom", "kmeet"] {
            assert!(
                page.body.contains(&format!("value=\"{value}\"")),
                "option value {value} {lang}"
            );
        }
        assert!(page.body.contains(">Jitsi</option>"), "brand Jitsi {lang}");
        assert!(page.body.contains(">kMeet</option>"), "brand kMeet {lang}");
        assert!(page.body.contains("30 Minute Meeting"), "host title {lang}");
        assert!(page.body.contains("value=\"30min\""), "host slug {lang}");
        assert!(
            page.body.contains("value=\"A quick call.\""),
            "host description {lang}"
        );
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            for leak in [
                "Scheduling rules",
                "Buffer before",
                "Duration (minutes)",
                "Current event types",
                "New event type",
                "Custom URL",
                "Video mode",
                "Create event type",
                "Save event type",
                "Video URL template",
                "Jitsi host",
            ] {
                assert!(!page.body.contains(leak), "no EN leak {leak:?} {lang}");
            }
        }
    }
    // Empty state: with no event type rows the list panel shows the
    // per-locale empty message instead of rows and edit forms.
    let empty_cfg = admin_cfg(ADMIN_PASSWORD);
    let empty_store = memory_store_seeded(&empty_cfg).await;
    sqlx::query("DELETE FROM event_types")
        .execute(empty_store.pool())
        .await
        .unwrap();
    let empty_app = router_for(empty_store, empty_cfg);
    let (empty_session, _) = admin_session(&empty_app, ADMIN_PASSWORD).await;
    for (lang, empty) in [
        ("en", "No event types yet. Create one below."),
        (
            "fr",
            "Aucun type d&#39;événement pour le moment. Créez-en un ci-dessous.",
        ),
        (
            "de",
            "Noch keine Termintypen vorhanden. Erstellen Sie unten einen.",
        ),
        ("es", "Aún no hay tipos de evento. Crea uno abajo."),
    ] {
        let cookie = format!("{empty_session}; bookie_lang={lang}");
        let page =
            admin_request(&empty_app, "GET", "/admin/event_types", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "empty state {lang}");
        assert!(
            page.body.contains("class=\"admin-empty\""),
            "empty class {lang}"
        );
        assert!(page.body.contains(empty), "empty message {lang}");
    }
}

/// Availability page (admin/availability.html) after the REQ-A1..A3
/// redesign: every fixed interface string — block title, headings, lede,
/// field labels, option labels, hint and the submit buttons — renders from
/// the per-locale AdminCopy table, while routes, the CSRF field, form
/// field names, option *values*, checkbox names and the seeded rule values
/// (weekday names, HH:MM times) stay untranslated. Each scope renders its
/// own pre-checked week form (no-JS admin workspace).
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn availability_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // The seeded config carries five global weekly rules
    // (monday–friday 09:00-17:00): the global week form pre-checks them
    // and pre-fills the shared hours; no date block exists yet, so the
    // block list shows its per-locale empty message.
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    #[allow(clippy::type_complexity)]
    let cases: [(&str, [(&str, &str); 19]); 4] = [
        (
            "en",
            [
                ("title", "<title>Availability · Bookie admin</title>"),
                ("heading", "<h1>Availability</h1>"),
                (
                    "lede",
                    "Weekly hours and date overrides decide which slots the booking page can offer.",
                ),
                ("weekly heading", "id=\"av-weekly-title\">Weekly hours</h2>"),
                ("days label", ">Days</legend>"),
                ("start label", "aria-label=\"Start"),
                ("end label", "aria-label=\"End"),
                (
                    "weekly hint",
                    "Each checked day keeps its own hours; unchecked days are removed for this scope.",
                ),
                ("scope label", ">Scope</label>"),
                ("event id label", ">Event type ID</label>"),
                ("scope global option", ">Global</option>"),
                ("scope event option", ">Event</option>"),
                ("weekly submit", ">Save weekly hours</button>"),
                ("blocks heading", "id=\"av-blocks-title\">Unavailable</h2>"),
                ("block start label", ">First date</label>"),
                ("block end label", ">Last date</label>"),
                ("block add submit", ">Add block</button>"),
                ("blocks list heading", "<h3>Existing blocks</h3>"),
                ("blocks empty", "No unavailable blocks yet."),
            ],
        ),
        (
            "fr",
            [
                ("title", "<title>Disponibilités · Admin Bookie</title>"),
                ("heading", "<h1>Disponibilités</h1>"),
                (
                    "lede",
                    "Les horaires hebdomadaires et les exceptions de date décident quels créneaux la page de réservation peut proposer.",
                ),
                (
                    "weekly heading",
                    "id=\"av-weekly-title\">Horaires hebdomadaires</h2>",
                ),
                ("days label", ">Jours</legend>"),
                ("start label", "aria-label=\"Début"),
                ("end label", "aria-label=\"Fin"),
                (
                    "weekly hint",
                    "Chaque jour coché conserve ses propres horaires ; les jours non cochés sont supprimés pour cette portée.",
                ),
                ("scope label", ">Portée</label>"),
                ("event id label", ">ID du type d&#39;événement</label>"),
                ("scope global option", ">Global</option>"),
                ("scope event option", ">Événement</option>"),
                (
                    "weekly submit",
                    ">Enregistrer les horaires hebdomadaires</button>",
                ),
                (
                    "blocks heading",
                    "id=\"av-blocks-title\">Non disponible</h2>",
                ),
                ("block start label", ">Première date</label>"),
                ("block end label", ">Dernière date</label>"),
                ("block add submit", ">Ajouter le bloc</button>"),
                ("blocks list heading", "<h3>Blocs existants</h3>"),
                (
                    "blocks empty",
                    "Aucun bloc d&#39;indisponibilité pour le moment.",
                ),
            ],
        ),
        (
            "de",
            [
                ("title", "<title>Verfügbarkeit · Bookie Admin</title>"),
                ("heading", "<h1>Verfügbarkeit</h1>"),
                (
                    "lede",
                    "Wöchentliche Zeiten und Datumsüberschreibungen bestimmen, welche Slots die Buchungsseite anbieten kann.",
                ),
                (
                    "weekly heading",
                    "id=\"av-weekly-title\">Wöchentliche Zeiten</h2>",
                ),
                ("days label", ">Tage</legend>"),
                ("start label", "aria-label=\"Beginn"),
                ("end label", "aria-label=\"Ende"),
                (
                    "weekly hint",
                    "Jeder aktivierte Tag behält seine eigenen Zeiten; nicht aktivierte Tage werden für diesen Bereich entfernt.",
                ),
                ("scope label", ">Geltungsbereich</label>"),
                ("event id label", ">Termintyp-ID</label>"),
                ("scope global option", ">Global</option>"),
                ("scope event option", ">Termin</option>"),
                ("weekly submit", ">Wöchentliche Zeiten speichern</button>"),
                (
                    "blocks heading",
                    "id=\"av-blocks-title\">Nicht verfügbar</h2>",
                ),
                ("block start label", ">Erstes Datum</label>"),
                ("block end label", ">Letztes Datum</label>"),
                ("block add submit", ">Block hinzufügen</button>"),
                ("blocks list heading", "<h3>Vorhandene Blöcke</h3>"),
                ("blocks empty", "Noch keine Sperrblöcke vorhanden."),
            ],
        ),
        (
            "es",
            [
                (
                    "title",
                    "<title>Disponibilidad · Administración de Bookie</title>",
                ),
                ("heading", "<h1>Disponibilidad</h1>"),
                (
                    "lede",
                    "Los horarios semanales y las excepciones de fecha deciden qué franjas puede ofrecer la página de reserva.",
                ),
                (
                    "weekly heading",
                    "id=\"av-weekly-title\">Horarios semanales</h2>",
                ),
                ("days label", ">Días</legend>"),
                ("start label", "aria-label=\"Inicio"),
                ("end label", "aria-label=\"Fin"),
                (
                    "weekly hint",
                    "Cada día marcado conserva sus propios horarios; los días sin marcar se eliminan para este ámbito.",
                ),
                ("scope label", ">Ámbito</label>"),
                ("event id label", ">ID del tipo de evento</label>"),
                ("scope global option", ">Global</option>"),
                ("scope event option", ">Evento</option>"),
                ("weekly submit", ">Guardar horarios semanales</button>"),
                (
                    "blocks heading",
                    "id=\"av-blocks-title\">No disponible</h2>",
                ),
                ("block start label", ">Primera fecha</label>"),
                ("block end label", ">Última fecha</label>"),
                ("block add submit", ">Añadir bloque</button>"),
                ("blocks list heading", "<h3>Bloques existentes</h3>"),
                ("blocks empty", "Aún no hay bloques de no disponibilidad."),
            ],
        ),
    ];
    for (lang, expected) in cases {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", "/admin/availability", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "availability {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        for (what, literal) in expected {
            assert!(
                page.body.contains(literal),
                "{what} {lang}: missing {literal:?}"
            );
        }
        // Untranslated contract: routes, CSRF field, form field names,
        // option values, checkbox names and the seeded rule values are
        // identical in every locale.
        assert!(
            page.body
                .contains("action=\"/admin/availability/weekly/save\"")
        );
        assert!(page.body.contains("action=\"/admin/availability/blocks\""));
        for name in ["csrf", "scope", "event_type_id", "start_date", "end_date"] {
            assert!(
                page.body.contains(&format!("name=\"{name}\"")),
                "field {name} {lang}"
            );
        }
        for index in 0..7 {
            assert!(
                page.body.contains(&format!("name=\"day_{index}\"")),
                "checkbox day_{index} {lang}"
            );
        }
        for index in 0..7 {
            assert!(
                page.body.contains(&format!("name=\"start_{index}\""))
                    && page.body.contains(&format!("name=\"end_{index}\"")),
                "per-day hours inputs {index} {lang}"
            );
        }
        for value in ["global", "event"] {
            assert!(
                page.body.contains(&format!("value=\"{value}\"")),
                "option value {value} {lang}"
            );
        }
        // Seeded rule values keep their technical form: weekday names and
        // HH:MM times pass through untranslated, and the global form
        // pre-checks the five seeded weekdays with their hours.
        for day in [
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
        ] {
            assert!(page.body.contains(day), "rule day {day} {lang}");
        }
        assert!(page.body.contains("value=\"09:00\""), "rule start {lang}");
        assert!(page.body.contains("value=\"17:00\""), "rule end {lang}");
        assert!(page.body.contains("checked"), "pre-checked days {lang}");
        // REQ-A2: the obsolete single-day and override forms are gone.
        assert!(
            !page
                .body
                .contains("action=\"/admin/availability/overrides\"")
        );
        assert!(!page.body.contains("name=\"kind\""));
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            for leak in [
                "<title>Availability · Bookie admin</title>",
                "<h1>Availability</h1>",
                "Weekly hours and date overrides",
                ">Days</legend>",
                "Each checked day keeps its own hours",
                ">Save weekly hours</button>",
                ">Unavailable</h2>",
                ">First date</label>",
                ">Add block</button>",
                "<h3>Existing blocks</h3>",
                "No unavailable blocks yet.",
                ">Event type ID</label>",
            ] {
                assert!(!page.body.contains(leak), "no EN leak {leak:?} {lang}");
            }
        }
    }
}

/// Calendars page (admin/calendars.html): every fixed interface string —
/// block title, headings, lede, table headers, field labels, password
/// hint and the add/save/delete buttons — renders from the per-locale
/// AdminCopy table, while routes, the CSRF/confirm fields, form field
/// names, input types/values and host-entered connection data (base URL,
/// username) stay untranslated. The per-connection edit heading
/// translates only its leading verb; the `username` suffix stays
/// literal.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn calendars_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // One connection row: the list table plus the per-connection edit and
    // delete forms render, and its URL/username must pass through
    // untranslated in every locale.
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
         VALUES (?, ?, ?, 1, 1)",
    )
    .bind("https://caldav.example.com/cal/")
    .bind("host@example.com")
    .bind(b"fixture-secret".to_vec())
    .execute(store.pool())
    .await
    .unwrap();
    let (cal_id,): (i64,) = sqlx::query_as("SELECT id FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    let cases: [(&str, [(&str, &str); 19]); 4] = [
        (
            "en",
            [
                (
                    "title",
                    "<title>Calendar connections · Bookie admin</title>",
                ),
                ("heading", "<h1>Calendar connections</h1>"),
                (
                    "lede",
                    "Credentials are write-only and never rendered back.",
                ),
                (
                    "list heading",
                    "id=\"cal-list-title\">Connected calendars</h2>",
                ),
                ("th url", ">URL</th>"),
                ("th username", ">Username</th>"),
                ("th enabled", ">Enabled</th>"),
                ("th private", ">Private hosts</th>"),
                ("add heading", "id=\"cal-add-title\">Add calendar</h2>"),
                ("url label", ">CalDAV URL</label>"),
                ("username label", ">Username</label>"),
                ("password label", ">Password</label>"),
                ("allow private label", ">Allow private hosts</label>"),
                ("add submit", ">Add calendar</button>"),
                ("edit heading", ">Edit host@example.com</h2>"),
                ("password hint", "Leave blank to keep the current password."),
                ("save submit", ">Save calendar</button>"),
                (
                    "delete confirm",
                    "Delete this calendar? Past bookings will keep their original calendar reference.",
                ),
                ("delete submit", ">Yes, delete</button>"),
            ],
        ),
        (
            "fr",
            [
                (
                    "title",
                    "<title>Connexions calendrier · Admin Bookie</title>",
                ),
                ("heading", "<h1>Connexions calendrier</h1>"),
                (
                    "lede",
                    "Les identifiants sont en écriture seule et ne sont jamais réaffichés.",
                ),
                (
                    "list heading",
                    "id=\"cal-list-title\">Calendriers connectés</h2>",
                ),
                ("th url", ">URL</th>"),
                ("th username", ">Nom d&#39;utilisateur</th>"),
                ("th enabled", ">Activé</th>"),
                ("th private", ">Hôtes privés</th>"),
                (
                    "add heading",
                    "id=\"cal-add-title\">Ajouter un calendrier</h2>",
                ),
                ("url label", ">URL CalDAV</label>"),
                ("username label", ">Nom d&#39;utilisateur</label>"),
                ("password label", ">Mot de passe</label>"),
                ("allow private label", ">Autoriser les hôtes privés</label>"),
                ("add submit", ">Ajouter le calendrier</button>"),
                ("edit heading", ">Modifier host@example.com</h2>"),
                (
                    "password hint",
                    "Laissez vide pour conserver le mot de passe actuel.",
                ),
                ("save submit", ">Enregistrer le calendrier</button>"),
                (
                    "delete confirm",
                    "Supprimer ce calendrier ? Les réservations passées conserveront leur référence calendrier d&#39;origine.",
                ),
                ("delete submit", ">Oui, supprimer</button>"),
            ],
        ),
        (
            "de",
            [
                (
                    "title",
                    "<title>Kalenderverbindungen · Bookie Admin</title>",
                ),
                ("heading", "<h1>Kalenderverbindungen</h1>"),
                (
                    "lede",
                    "Zugangsdaten sind nur schreibbar und werden niemals zurückgegeben.",
                ),
                (
                    "list heading",
                    "id=\"cal-list-title\">Verbundene Kalender</h2>",
                ),
                ("th url", ">URL</th>"),
                ("th username", ">Benutzername</th>"),
                ("th enabled", ">Aktiviert</th>"),
                ("th private", ">Private Hosts</th>"),
                (
                    "add heading",
                    "id=\"cal-add-title\">Kalender hinzufügen</h2>",
                ),
                ("url label", ">CalDAV-URL</label>"),
                ("username label", ">Benutzername</label>"),
                ("password label", ">Passwort</label>"),
                ("allow private label", ">Private Hosts erlauben</label>"),
                ("add submit", ">Kalender hinzufügen</button>"),
                ("edit heading", ">Bearbeiten host@example.com</h2>"),
                (
                    "password hint",
                    "Leer lassen, um das aktuelle Passwort zu behalten.",
                ),
                ("save submit", ">Kalender speichern</button>"),
                (
                    "delete confirm",
                    "Diesen Kalender löschen? Vergangene Buchungen behalten ihre ursprüngliche Kalenderreferenz.",
                ),
                ("delete submit", ">Ja, löschen</button>"),
            ],
        ),
        (
            "es",
            [
                (
                    "title",
                    "<title>Conexiones de calendario · Administración de Bookie</title>",
                ),
                ("heading", "<h1>Conexiones de calendario</h1>"),
                (
                    "lede",
                    "Las credenciales son de solo escritura y nunca se vuelven a mostrar.",
                ),
                (
                    "list heading",
                    "id=\"cal-list-title\">Calendarios conectados</h2>",
                ),
                ("th url", ">URL</th>"),
                ("th username", ">Nombre de usuario</th>"),
                ("th enabled", ">Habilitado</th>"),
                ("th private", ">Hosts privados</th>"),
                ("add heading", "id=\"cal-add-title\">Añadir calendario</h2>"),
                ("url label", ">URL de CalDAV</label>"),
                ("username label", ">Nombre de usuario</label>"),
                ("password label", ">Contraseña</label>"),
                ("allow private label", ">Permitir hosts privados</label>"),
                ("add submit", ">Añadir calendario</button>"),
                ("edit heading", ">Editar host@example.com</h2>"),
                (
                    "password hint",
                    "Déjalo en blanco para conservar la contraseña actual.",
                ),
                ("save submit", ">Guardar calendario</button>"),
                (
                    "delete confirm",
                    "¿Eliminar este calendario? Las reservas pasadas conservarán su referencia de calendario original.",
                ),
                ("delete submit", ">Sí, eliminar</button>"),
            ],
        ),
    ];
    for (lang, expected) in cases {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", "/admin/calendars", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "calendars {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        for (what, literal) in expected {
            assert!(
                page.body.contains(literal),
                "{what} {lang}: missing {literal:?}"
            );
        }
        // Untranslated contract: routes, CSRF/confirm fields, form field
        // names, input types/values and the host-entered connection data
        // are identical in every locale.
        assert!(page.body.contains("action=\"/admin/calendars\""));
        assert!(
            page.body
                .contains(&format!("action=\"/admin/calendars/{cal_id}/edit\""))
        );
        assert!(
            page.body
                .contains(&format!("action=\"/admin/calendars/{cal_id}/delete\""))
        );
        for name in [
            "csrf",
            "base_url",
            "username",
            "password",
            "allow_private",
            "confirm",
        ] {
            assert!(
                page.body.contains(&format!("name=\"{name}\"")),
                "field {name} {lang}"
            );
        }
        for input_type in ["url", "password", "checkbox", "hidden"] {
            assert!(
                page.body.contains(&format!("type=\"{input_type}\"")),
                "input type {input_type} {lang}"
            );
        }
        assert!(page.body.contains("value=\"1\""), "checkbox value {lang}");
        assert!(page.body.contains("value=\"yes\""), "confirm value {lang}");
        assert!(
            page.body.contains("https://caldav.example.com/cal/"),
            "host base url {lang}"
        );
        assert!(
            page.body.contains("host@example.com"),
            "host username {lang}"
        );
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            for leak in [
                "Calendar connections",
                "Connected calendars",
                "No calendars connected",
                ">Username</th>",
                ">Username</label>",
                ">Enabled</th>",
                ">Private hosts</th>",
                "Add calendar",
                ">Password</label>",
                "Allow private hosts",
                "Leave blank to keep the current password",
                "Save calendar",
                "Yes, delete",
                ">Edit host@example.com",
            ] {
                assert!(!page.body.contains(leak), "no EN leak {leak:?} {lang}");
            }
        }
    }
    // Empty state: with no connection rows the list panel shows the
    // per-locale empty message instead of the table.
    let empty_cfg = admin_cfg(ADMIN_PASSWORD);
    let empty_store = memory_store_seeded(&empty_cfg).await;
    let empty_app = router_for(empty_store, empty_cfg);
    let (empty_session, _) = admin_session(&empty_app, ADMIN_PASSWORD).await;
    for (lang, empty) in [
        ("en", "No calendars connected"),
        ("fr", "Aucun calendrier connecté"),
        ("de", "Keine Kalender verbunden"),
        ("es", "No hay calendarios conectados"),
    ] {
        let cookie = format!("{empty_session}; bookie_lang={lang}");
        let page = admin_request(&empty_app, "GET", "/admin/calendars", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "empty state {lang}");
        assert!(
            page.body.contains("class=\"admin-empty\""),
            "empty class {lang}"
        );
        assert!(page.body.contains(empty), "empty message {lang}");
        // The add form and its technical values still render.
        assert!(page.body.contains("action=\"/admin/calendars\""));
        assert!(page.body.contains("name=\"base_url\""));
        if lang != "en" {
            assert!(
                !page.body.contains("No calendars connected"),
                "no EN leak {lang}"
            );
        }
    }
}

/// Bookings list page (admin/bookings.html): every fixed interface
/// string — block title, heading, lede, empty state, all six table
/// headers, the per-row cancel link and the handler-made calendar sync
/// diagnostic message — renders from the per-locale AdminCopy table,
/// while booking data (attendee name, status, sync state CSS-class
/// suffix, ID, timestamp) and routes stay untranslated.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn bookings_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // One confirmed booking row: the table renders with a cancel link,
    // and its data must pass through untranslated in every locale.
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let (booking_id,): (i64,) = sqlx::query_as(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'Europe/Paris', \
         '2026-12-07T08:00:00Z', '2026-12-07T08:30:00Z', 'Alice', 'alice@example.com') \
         RETURNING id",
    )
    .bind(event_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    let cases: [(&str, [(&str, &str); 11]); 4] = [
        (
            "en",
            [
                ("title", "<title>Bookings · Bookie admin</title>"),
                ("heading", "<h1>Bookings</h1>"),
                (
                    "lede",
                    "Every booking with its status and calendar sync state, newest first.",
                ),
                ("th booking", ">Booking</th>"),
                ("th attendee", ">Attendee</th>"),
                ("th start", ">Start</th>"),
                ("th status", ">Status</th>"),
                ("th sync", ">Calendar sync</th>"),
                ("th actions", ">Actions</th>"),
                ("cancel link", ">Cancel booking</a>"),
                ("sync message", "No calendar write-back configured"),
            ],
        ),
        (
            "fr",
            [
                ("title", "<title>Réservations · Admin Bookie</title>"),
                ("heading", "<h1>Réservations</h1>"),
                (
                    "lede",
                    "Chaque réservation avec son statut et son état de synchronisation calendrier, de la plus récente à la plus ancienne.",
                ),
                ("th booking", ">Réservation</th>"),
                ("th attendee", ">Participant</th>"),
                ("th start", ">Début</th>"),
                ("th status", ">Statut</th>"),
                ("th sync", ">Synchronisation calendrier</th>"),
                ("th actions", ">Actions</th>"),
                ("cancel link", ">Annuler la réservation</a>"),
                ("sync message", "Aucune écriture calendrier configurée"),
            ],
        ),
        (
            "de",
            [
                ("title", "<title>Buchungen · Bookie Admin</title>"),
                ("heading", "<h1>Buchungen</h1>"),
                (
                    "lede",
                    "Jede Buchung mit ihrem Status und ihrem Kalender-Synchronisationsstatus, neueste zuerst.",
                ),
                ("th booking", ">Buchung</th>"),
                ("th attendee", ">Teilnehmer</th>"),
                ("th start", ">Beginn</th>"),
                ("th status", ">Status</th>"),
                ("th sync", ">Kalender-Synchronisation</th>"),
                ("th actions", ">Aktionen</th>"),
                ("cancel link", ">Buchung stornieren</a>"),
                ("sync message", "Keine Kalender-Rückschreibung konfiguriert"),
            ],
        ),
        (
            "es",
            [
                (
                    "title",
                    "<title>Reservas · Administración de Bookie</title>",
                ),
                ("heading", "<h1>Reservas</h1>"),
                (
                    "lede",
                    "Cada reserva con su estado y su estado de sincronización de calendario, de la más reciente a la más antigua.",
                ),
                ("th booking", ">Reserva</th>"),
                ("th attendee", ">Asistente</th>"),
                ("th start", ">Inicio</th>"),
                ("th status", ">Estado</th>"),
                ("th sync", ">Sincronización de calendario</th>"),
                ("th actions", ">Acciones</th>"),
                ("cancel link", ">Cancelar reserva</a>"),
                ("sync message", "No hay escritura de calendario configurada"),
            ],
        ),
    ];
    for (lang, expected) in cases {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", "/admin/bookings", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "bookings {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        for (what, literal) in expected {
            assert!(
                page.body.contains(literal),
                "{what} {lang}: missing {literal:?}"
            );
        }
        // Untranslated contract: routes, booking data (ID, attendee
        // name, status, sync state CSS-class suffix, local_start) and
        // the cancel href are identical in every locale.
        assert!(
            page.body.contains(&format!("#{booking_id}")),
            "booking id {lang}"
        );
        assert!(page.body.contains("Alice"), "attendee name {lang}");
        assert!(
            page.body
                .contains(&format!("href=\"/admin/bookings/{booking_id}/cancel\"")),
            "cancel href {lang}"
        );
        assert!(page.body.contains(">confirmed</span>"), "status {lang}");
        assert!(
            page.body.contains("2026-12-07T09:00:00"),
            "local_start {lang}"
        );
        assert!(
            page.body.contains("sync-unwritten"),
            "sync state class {lang}"
        );
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            for leak in [
                "<title>Bookings · Bookie admin</title>",
                "<h1>Bookings</h1>",
                "Every booking with its status",
                ">Booking</th>",
                ">Attendee</th>",
                ">Start</th>",
                ">Calendar sync</th>",
                ">Cancel booking</a>",
                "No calendar write-back configured",
            ] {
                assert!(!page.body.contains(leak), "no EN leak {leak:?} {lang}");
            }
        }
    }
    // Empty state: with no booking rows the page shows the per-locale
    // empty message instead of the table.
    let empty_cfg = admin_cfg(ADMIN_PASSWORD);
    let empty_store = memory_store_seeded(&empty_cfg).await;
    let empty_app = router_for(empty_store, empty_cfg);
    let (empty_session, _) = admin_session(&empty_app, ADMIN_PASSWORD).await;
    for (lang, empty) in [
        ("en", "No bookings yet."),
        ("fr", "Aucune réservation pour le moment."),
        ("de", "Noch keine Buchungen vorhanden."),
        ("es", "Aún no hay reservas."),
    ] {
        let cookie = format!("{empty_session}; bookie_lang={lang}");
        let page = admin_request(&empty_app, "GET", "/admin/bookings", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "empty state {lang}");
        assert!(
            page.body.contains("class=\"admin-empty\""),
            "empty class {lang}"
        );
        assert!(page.body.contains(empty), "empty message {lang}");
        if lang != "en" {
            assert!(!page.body.contains("No bookings yet"), "no EN leak {lang}");
        }
    }
}

/// Booking cancel confirmation page (admin/booking_cancel_confirm.html):
/// every fixed interface string — block title, heading, lede, summary
/// prefix, the four question sentence fragments, meta note, submit
/// button and back link — renders from the per-locale AdminCopy table,
/// while the interleaved runtime data (booking ID, attendee name, local
/// start), routes, the CSRF field and form attributes stay untranslated.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn booking_cancel_confirm_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let (booking_id,): (i64,) = sqlx::query_as(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'Europe/Paris', \
         '2026-12-07T08:00:00Z', '2026-12-07T08:30:00Z', 'Alice', 'alice@example.com') \
         RETURNING id",
    )
    .bind(event_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    let app = router_for(store, cfg);
    let (session, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let uri = format!("/admin/bookings/{booking_id}/cancel");
    // Static per-locale copy literals; dynamic values (booking_id, csrf,
    // uri) are asserted separately in the loop body below.
    let cases: [(&str, [(&str, &str); 8]); 4] = [
        (
            "en",
            [
                ("title", "<title>Cancel booking · Bookie admin</title>"),
                ("heading", "<h1>Cancel booking</h1>"),
                (
                    "lede",
                    "Confirm the cancellation below. This notifies the attendee and queues calendar cleanup.",
                ),
                (
                    "meta",
                    "The booking history will remain available. Calendar cleanup and notifications will be queued.",
                ),
                ("submit", ">Cancel booking</button>"),
                ("back link", ">Back to bookings</a>"),
                ("csrf field", "name=\"csrf\""),
                ("post method", "method=\"post\""),
            ],
        ),
        (
            "fr",
            [
                (
                    "title",
                    "<title>Annuler la réservation · Admin Bookie</title>",
                ),
                ("heading", "<h1>Annuler la réservation</h1>"),
                (
                    "lede",
                    "Confirmez l&#39;annulation ci-dessous. Cela notifie le participant et met en file d&#39;attente le nettoyage calendrier.",
                ),
                (
                    "meta",
                    "L&#39;historique de la réservation restera disponible. Le nettoyage calendrier et les notifications seront mis en file d&#39;attente.",
                ),
                ("submit", ">Annuler la réservation</button>"),
                ("back link", ">Retour aux réservations</a>"),
                ("csrf field", "name=\"csrf\""),
                ("post method", "method=\"post\""),
            ],
        ),
        (
            "de",
            [
                ("title", "<title>Buchung stornieren · Bookie Admin</title>"),
                ("heading", "<h1>Buchung stornieren</h1>"),
                (
                    "lede",
                    "Bestätigen Sie die Stornierung unten. Dies benachrichtigt den Teilnehmer und reiht die Kalender-Bereinigung ein.",
                ),
                (
                    "meta",
                    "Der Buchungsverlauf bleibt verfügbar. Kalender-Bereinigung und Benachrichtigungen werden eingereiht.",
                ),
                ("submit", ">Buchung stornieren</button>"),
                ("back link", ">Zurück zu den Buchungen</a>"),
                ("csrf field", "name=\"csrf\""),
                ("post method", "method=\"post\""),
            ],
        ),
        (
            "es",
            [
                (
                    "title",
                    "<title>Cancelar reserva · Administración de Bookie</title>",
                ),
                ("heading", "<h1>Cancelar reserva</h1>"),
                (
                    "lede",
                    "Confirma la cancelación a continuación. Esto notifica al asistente y pone en cola la limpieza del calendario.",
                ),
                (
                    "meta",
                    "El historial de la reserva permanecerá disponible. La limpieza del calendario y las notificaciones se pondrán en cola.",
                ),
                ("submit", ">Cancelar reserva</button>"),
                ("back link", ">Volver a las reservas</a>"),
                ("csrf field", "name=\"csrf\""),
                ("post method", "method=\"post\""),
            ],
        ),
    ];
    // Per-locale dynamic fragments (interleaved with untranslated data).
    let dynamic: [(&str, &str, &str); 4] = [
        (
            "en",
            &format!("id=\"cancel-summary\">Booking #{booking_id}</h2>"),
            &format!("<p>Cancel booking #{booking_id} for Alice at 2026-12-07T09:00:00?</p>"),
        ),
        (
            "fr",
            &format!("id=\"cancel-summary\">Réservation n°{booking_id}</h2>"),
            &format!(
                "<p>Annuler la réservation n°{booking_id} de Alice du 2026-12-07T09:00:00 ?</p>"
            ),
        ),
        (
            "de",
            &format!("id=\"cancel-summary\">Buchung #{booking_id}</h2>"),
            &format!("<p>Buchung #{booking_id} für Alice am 2026-12-07T09:00:00 stornieren?</p>"),
        ),
        (
            "es",
            &format!("id=\"cancel-summary\">Reserva n°{booking_id}</h2>"),
            &format!(
                "<p>¿Cancelar la reserva n°{booking_id} de Alice del 2026-12-07T09:00:00?</p>"
            ),
        ),
    ];
    for (lang, expected) in cases {
        let cookie = format!("{session}; bookie_lang={lang}");
        let page = admin_request(&app, "GET", &uri, None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "cancel confirm {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        for (what, literal) in expected {
            assert!(
                page.body.contains(literal),
                "{what} {lang}: missing {literal:?}"
            );
        }
        // Dynamic per-locale fragments interleaved with untranslated data.
        let (_, summary, question) = dynamic
            .iter()
            .find(|(l, _, _)| *l == lang)
            .expect("dynamic case for locale");
        assert!(page.body.contains(summary), "summary {lang}");
        assert!(page.body.contains(question), "question {lang}");
        // Untranslated contract: form action, CSRF value, back-link href
        // and the interleaved runtime data are identical in every locale.
        assert!(
            page.body.contains(&format!("action=\"{uri}\"")),
            "form action {lang}"
        );
        assert!(
            page.body.contains(&format!("value=\"{csrf}\"")),
            "csrf value {lang}"
        );
        assert!(
            page.body.contains("href=\"/admin/bookings\""),
            "back href {lang}"
        );
        // No English copy leaks into the translated catalogues.
        if lang != "en" {
            for leak in [
                "<title>Cancel booking · Bookie admin</title>",
                "<h1>Cancel booking</h1>",
                "Confirm the cancellation below",
                "The booking history will remain available",
                ">Cancel booking</button>",
                ">Back to bookings</a>",
            ] {
                assert!(!page.body.contains(leak), "no EN leak {leak:?} {lang}");
            }
        }
    }
}

/// Availability troubleshooter page (admin/troubleshoot.html): every fixed
/// interface string — block title, heading, lede, form heading, the three
/// field labels, the submit button, the result and open-slots headings and
/// the back link — renders from the per-locale AdminCopy table, while
/// routes, form field names, input types, echoed input values and
/// handler-made diagnostics (error message, reason code, explanation,
/// slot times) stay untranslated.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn troubleshoot_page_follows_locale_with_authenticated_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let app = router_for(store, cfg);
    let (session, _) = admin_session(&app, ADMIN_PASSWORD).await;
    #[allow(clippy::type_complexity)]
    let cases: [(
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
    ); 4] = [
        (
            "en",
            "Availability troubleshooter · Bookie",
            "Availability troubleshooter",
            "Read-only check using the same availability engine as the booking page.",
            "Check a slot",
            "Event type",
            "Date",
            "Time (optional)",
            "Check availability",
            "Result",
            "Open slots",
            "Back to dashboard",
        ),
        (
            "fr",
            "Diagnostic des disponibilités · Bookie",
            "Diagnostic des disponibilités",
            "Vérification en lecture seule utilisant le même moteur de disponibilités que la page de réservation.",
            "Vérifier un créneau",
            "Type d&#39;événement",
            "Date",
            "Heure (facultative)",
            "Vérifier la disponibilité",
            "Résultat",
            "Créneaux disponibles",
            "Retour au tableau de bord",
        ),
        (
            "de",
            "Verfügbarkeits-Fehlersuche · Bookie",
            "Verfügbarkeits-Fehlersuche",
            "Schreibgeschützte Prüfung mit derselben Verfügbarkeits-Engine wie auf der Buchungsseite.",
            "Slot prüfen",
            "Termintyp",
            "Datum",
            "Uhrzeit (optional)",
            "Verfügbarkeit prüfen",
            "Ergebnis",
            "Freie Slots",
            "Zurück zum Dashboard",
        ),
        (
            "es",
            "Solucionador de disponibilidad · Bookie",
            "Solucionador de disponibilidad",
            "Comprobación de solo lectura que usa el mismo motor de disponibilidad que la página de reserva.",
            "Comprobar una franja",
            "Tipo de evento",
            "Fecha",
            "Hora (opcional)",
            "Comprobar disponibilidad",
            "Resultado",
            "Franjas libres",
            "Volver al panel",
        ),
    ];
    for (
        lang,
        title,
        heading,
        lede,
        form_heading,
        event_label,
        date_label,
        time_label,
        submit,
        result_heading,
        slots_heading,
        back_link,
    ) in cases
    {
        let cookie = format!("{session}; bookie_lang={lang}");
        // Form-only render (no query parameters).
        let page = admin_request(&app, "GET", "/admin/troubleshoot", None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "troubleshoot form {lang}");
        assert!(page.body.contains(&format!("<html lang=\"{lang}\"")));
        assert!(
            page.body.contains(&format!("<title>{title}</title>")),
            "title {lang}"
        );
        assert!(
            page.body.contains(&format!("<h1>{heading}</h1>")),
            "heading {lang}"
        );
        assert!(page.body.contains(lede), "lede {lang}");
        assert!(
            page.body
                .contains(&format!("id=\"ts-form-title\">{form_heading}</h2>")),
            "form heading {lang}"
        );
        assert!(
            page.body.contains(&format!(">{event_label}</label>")),
            "event label {lang}"
        );
        assert!(
            page.body.contains(&format!(">{date_label}</label>")),
            "date label {lang}"
        );
        assert!(
            page.body.contains(&format!(">{time_label}</label>")),
            "time label {lang}"
        );
        assert!(
            page.body.contains(&format!(">{submit}</button>")),
            "submit {lang}"
        );
        assert!(
            page.body.contains(&format!(">{back_link}</a>")),
            "back link {lang}"
        );
        // Untranslated contract on the form render: route, method, field
        // names, input types and the back href are identical in every
        // locale.
        assert!(page.body.contains("action=\"/admin/troubleshoot\""));
        assert!(page.body.contains("method=\"get\""));
        for name in ["event", "date", "time"] {
            assert!(
                page.body.contains(&format!("name=\"{name}\"")),
                "field {name} {lang}"
            );
        }
        for input_type in ["number", "date", "time"] {
            assert!(
                page.body.contains(&format!("type=\"{input_type}\"")),
                "input type {input_type} {lang}"
            );
        }
        assert!(page.body.contains("href=\"/admin\""), "back href {lang}");
        // Rule-exclusion render (Saturday 2026-12-12 has no weekly rule):
        // the result heading is per-locale while the reason code, its data
        // attribute and the handler-made explanation stay untranslated.
        let result = admin_request(
            &app,
            "GET",
            &format!("/admin/troubleshoot?event={event_id}&date=2026-12-12"),
            None,
            Some(&cookie),
        )
        .await;
        assert_eq!(result.status, StatusCode::OK, "troubleshoot result {lang}");
        assert!(
            result
                .body
                .contains(&format!("id=\"ts-result-title\">{result_heading}</h2>")),
            "result heading {lang}"
        );
        assert!(
            result.body.contains("data-reason-code=\"outside_hours\""),
            "reason attribute {lang}"
        );
        assert!(
            result.body.contains(">outside_hours</span>"),
            "reason code {lang}"
        );
        // The reason code stays stable; the explanation is localized.
        let explanation = match lang {
            "fr" => {
                "Aucune règle hebdomadaire, exception valide ou ouverture de grille de créneaux ne couvre cette date/heure."
            }
            "de" => {
                "Keine Wochenregel, gültige Überschreibung oder Slot-Raster-Öffnung deckt dieses Datum/diese Uhrzeit ab."
            }
            "es" => {
                "Ninguna regla semanal, excepción válida o apertura de cuadrícula de franjas cubre esta fecha/hora."
            }
            _ => "No weekly rule, valid override, or slot grid opening covers this date/time.",
        };
        assert!(result.body.contains(explanation), "explanation {lang}");
        // Open-slots render (Monday 2026-12-07 is inside the seeded weekly
        // hours): the slots heading is per-locale while the slot times and
        // the handler-made explanation stay untranslated.
        let slots = admin_request(
            &app,
            "GET",
            &format!("/admin/troubleshoot?event={event_id}&date=2026-12-07"),
            None,
            Some(&cookie),
        )
        .await;
        assert_eq!(slots.status, StatusCode::OK, "troubleshoot slots {lang}");
        assert!(
            slots
                .body
                .contains(&format!("id=\"ts-slots-title\">{slots_heading}</h2>")),
            "slots heading {lang}"
        );
        assert!(
            slots.body.contains("class=\"admin-slot-list\""),
            "slot list {lang}"
        );
        assert!(slots.body.contains("<li>09:00</li>"), "slot time {lang}");
        let available = match lang {
            "fr" => "Le moteur de disponibilités signale des créneaux libres pour cette demande.",
            "de" => "Die Verfügbarkeits-Engine meldet freie Slots für diese Anfrage.",
            "es" => "El motor de disponibilidad informa de franjas libres para esta solicitud.",
            _ => "The availability engine reports open slot(s) for this request.",
        };
        assert!(slots.body.contains(available), "slots explanation {lang}");
        // No English copy leaks into the translated catalogues. The date
        // label is excluded: FR shares the EN word "Date".
        if lang != "en" {
            for leak in [
                "<title>Availability troubleshooter · Bookie</title>",
                "<h1>Availability troubleshooter</h1>",
                "Read-only check using the same availability engine",
                "id=\"ts-form-title\">Check a slot</h2>",
                ">Event type</label>",
                ">Time (optional)</label>",
                ">Check availability</button>",
                ">Back to dashboard</a>",
            ] {
                assert!(!page.body.contains(leak), "no EN leak {leak:?} {lang}");
            }
            for leak in [
                "id=\"ts-result-title\">Result</h2>",
                "id=\"ts-slots-title\">Open slots</h2>",
            ] {
                assert!(!result.body.contains(leak), "no EN leak {leak:?} {lang}");
                assert!(!slots.body.contains(leak), "no EN leak {leak:?} {lang}");
            }
        }
    }
}

/// Full contents of the two availability tables, for the unchanged-DB
/// assertions around rejected availability POSTs.
type WeeklyRule = (i64, Option<i64>, i64, String, String);
type DateOverride = (
    i64,
    Option<i64>,
    String,
    String,
    Option<String>,
    Option<String>,
);

async fn availability_tables(store: &bookie::db::Store) -> (Vec<WeeklyRule>, Vec<DateOverride>) {
    let rules: Vec<WeeklyRule> = sqlx::query_as(
        "SELECT id, event_type_id, day_of_week, start_hhmm, end_hhmm \
         FROM availability_rules ORDER BY id",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    let overrides: Vec<DateOverride> = sqlx::query_as(
        "SELECT id, event_type_id, date, kind, start_hhmm, end_hhmm \
             FROM date_overrides ORDER BY id",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    (rules, overrides)
}

/// Availability form validation errors after the REQ-A1..A3 redesign
/// (weekly-save + date-block POSTs): every handler-made error message
/// renders from the per-locale AdminCopy table for the session locale,
/// while the validation order, the 422 status, the CSRF gate and the
/// database stay exactly as before — each rejected POST leaves
/// `availability_rules` and `date_overrides` unchanged.
///
/// Every POST is genuinely authenticated (real session cookie) and
/// carries the valid CSRF token; a forged token is still refused with
/// 403. Each error message is asserted in each of the four locales.
#[tokio::test]
async fn availability_validation_errors_follow_locale_with_authenticated_post() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (session, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // The rejection scenarios, identical in every locale — only the
    // rendered message changes. Each tuple is (path, form fields after
    // the CSRF token, English message for the no-leak assertion).
    let scenarios: [(&str, &str, &str); 6] = [
        (
            "/admin/availability/weekly/save",
            "scope=global&day_0=on&start_0=25:00&end_0=17:00",
            "Invalid time range.",
        ),
        (
            "/admin/availability/weekly/save",
            "scope=global&day_0=on&start_0=17:00&end_0=09:00",
            "Start must be before end.",
        ),
        (
            "/admin/availability/weekly/save",
            "scope=tenant&day_0=on&start_0=09:00&end_0=17:00",
            "Invalid availability scope.",
        ),
        (
            "/admin/availability/blocks",
            "scope=global&start_date=not-a-date&end_date=2026-12-10",
            "Invalid date override.",
        ),
        (
            "/admin/availability/blocks",
            "scope=global&start_date=2026-12-12&end_date=2026-12-10",
            "End date must not be before start date.",
        ),
        (
            "/admin/availability/blocks",
            "scope=tenant&start_date=2026-12-10&end_date=2026-12-12",
            "Invalid availability scope.",
        ),
    ];
    let messages: [(&str, [&str; 6]); 4] = [
        (
            "en",
            [
                "Invalid time range.",
                "Start must be before end.",
                "Invalid availability scope.",
                "Invalid date override.",
                "End date must not be before start date.",
                "Invalid availability scope.",
            ],
        ),
        (
            "fr",
            [
                "Plage horaire invalide.",
                "Le début doit précéder la fin.",
                "Portée de disponibilité invalide.",
                "Exception de date invalide.",
                "La date de fin ne doit pas précéder la date de début.",
                "Portée de disponibilité invalide.",
            ],
        ),
        (
            "de",
            [
                "Ungültiger Zeitbereich.",
                "Der Beginn muss vor dem Ende liegen.",
                "Ungültiger Verfügbarkeits-Bereich.",
                "Ungültige Datumsüberschreibung.",
                "Das Enddatum darf nicht vor dem Startdatum liegen.",
                "Ungültiger Verfügbarkeits-Bereich.",
            ],
        ),
        (
            "es",
            [
                "Rango horario no válido.",
                "El inicio debe ser anterior al fin.",
                "Ámbito de disponibilidad no válido.",
                "Excepción de fecha no válida.",
                "La fecha de fin no debe ser anterior a la fecha de inicio.",
                "Ámbito de disponibilidad no válido.",
            ],
        ),
    ];
    for (lang, expected) in messages {
        let cookie = format!("{session}; bookie_lang={lang}");
        for ((path, fields, en_message), message) in
            scenarios.iter().copied().zip(expected.iter().copied())
        {
            let before = availability_tables(&store).await;
            let response = admin_request(
                &app,
                "POST",
                path,
                Some(&format!("csrf={csrf}&{fields}")),
                Some(&cookie),
            )
            .await;
            assert_eq!(
                response.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{path} {lang}"
            );
            // The session locale drove the render.
            assert!(
                response.body.contains(&format!("<html lang=\"{lang}\"")),
                "locale {lang}"
            );
            assert!(
                response.body.contains(message),
                "error message {message:?} {lang}"
            );
            // No English copy leaks into the translated catalogues.
            if lang != "en" {
                assert!(
                    !response.body.contains(en_message),
                    "no EN leak {en_message:?} {lang}"
                );
            }
            // The rejected POST wrote nothing.
            let after = availability_tables(&store).await;
            assert_eq!(before, after, "DB changed by rejected POST {path} {lang}");
        }
    }

    // The CSRF gate is untouched: the same POST with a forged token is
    // still refused with 403 before any validation, and writes nothing.
    let before = availability_tables(&store).await;
    let forged = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some("csrf=forged&scope=global&day_0=on&start_0=09:00&end_0=17:00"),
        Some(&format!("{session}; bookie_lang=fr")),
    )
    .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let after = availability_tables(&store).await;
    assert_eq!(before, after, "DB changed by forged-CSRF POST");
}

/// Same PNG with one IDAT byte flipped: header/dimensions intact, pixel
/// data corrupt (fixture shared with the branding regression suite).
const CORRUPT_PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x04\x00\x00\x00\x03\x08\x06\x00\x00\x00\xb4\xf4\xae\xc6\x00\x00\x00\x1a\x49\x44\x41\x54\x78\xda\x63\xbc\xa3\xa1\xf1\x9f\x01\xf6\x30\x1a\xa7\xcd\x44\x15\xd0\xb8\x83\xaa\x02\x00\xcb\xcd\x06\x8b\xc7\xdd\x8d\xe6\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
/// Valid solid-color PNG whose width exceeds the 2048 px limit — rejected
/// on the header before any pixel decoding.
const PNG_2049X1: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x08\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\xa5\xd6\x25\xcc\x00\x00\x00\x24\x49\x44\x41\x54\x78\xda\xed\xc1\x01\x0d\x00\x00\x04\x00\x30\x32\xe9\xa4\x93\xb4\xe4\xb0\xfd\xcf\xea\xd9\x00\x00\x00\x00\x00\x00\x00\x00\xde\x3b\x68\x53\x02\x33\xbe\xa0\xe6\x61\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
/// SVG payload — never accepted by the raster-only validator.
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";

/// Build a browser-shaped multipart/form-data body (same construction as
/// the branding regression suite).
fn multipart_body(boundary: &str, parts: &[(&str, Option<&str>, &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, filename, data) in parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        match filename {
            Some(filename) => body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            ),
            None => body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            ),
        }
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

/// POST a multipart body with a Cookie header; returns status + body.
async fn post_multipart(
    app: &axum::Router,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
    cookie: &str,
) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", content_type)
                .header("cookie", cookie)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// Full contents of the branding singleton row, for the unchanged-DB
/// assertions around rejected branding POSTs.
async fn branding_row(
    store: &bookie::db::Store,
) -> (String, Option<Vec<u8>>, Option<String>, Option<String>) {
    sqlx::query_as(
        "SELECT logo_position, logo_blob, logo_content_type, site_name \
         FROM branding WHERE id = 1",
    )
    .fetch_one(store.pool())
    .await
    .unwrap()
}

/// One branding rejection scenario: how the POST is built. Each scenario
/// maps to one error-message index in the per-locale tables of the test
/// below.
enum BrandingScenario {
    /// urlencoded form POST: (path, fields after the CSRF token).
    Form(&'static str, String),
    /// Multipart upload carrying a `logo` file part: (filename, bytes).
    Upload(&'static str, Vec<u8>),
    /// Multipart upload without any `logo` part.
    MissingLogo,
}

/// Branding form validation errors (logo upload, position and site-name
/// POSTs): every handler-made error message renders from the per-locale
/// AdminCopy table for the session locale, while the validation order,
/// the 422 status, the CSRF gate and the database stay exactly as before
/// — each rejected POST leaves the branding singleton row unchanged.
///
/// Every POST is genuinely authenticated (real session cookie) and
/// carries the valid CSRF token; a forged token is still refused with
/// 403. Each of the seven error messages is asserted in each of the four
/// locales.
///
/// Assertion strings containing apostrophes are written in their Askama
/// HTML-escaped form (&#39;), matching what the page actually renders.
#[tokio::test]
async fn branding_validation_errors_follow_locale_with_authenticated_post() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (session, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // The seven rejection scenarios, identical in every locale — only the
    // rendered message changes. The oversized logo (513 KiB) stays under
    // the route's body cap (512 KiB + 64 KiB framing slack) so it reaches
    // the handler's own size check.
    let scenarios: [(&str, BrandingScenario); 7] = [
        (
            "site name over 100 chars",
            BrandingScenario::Form(
                "/admin/branding/name",
                format!("site_name={}", "x".repeat(101)),
            ),
        ),
        (
            "invalid position",
            BrandingScenario::Form("/admin/branding/position", "position=middle".to_string()),
        ),
        ("missing logo field", BrandingScenario::MissingLogo),
        (
            "logo over 512 KiB",
            BrandingScenario::Upload("big.png", vec![0u8; 513 * 1024]),
        ),
        (
            "unsupported format",
            BrandingScenario::Upload("logo.svg", SVG.to_vec()),
        ),
        (
            "corrupt image",
            BrandingScenario::Upload("corrupt.png", CORRUPT_PNG.to_vec()),
        ),
        (
            "dimensions over the limit",
            BrandingScenario::Upload("wide.png", PNG_2049X1.to_vec()),
        ),
    ];
    // English messages, for the no-leak assertions (index-aligned with
    // `scenarios`).
    let en_messages: [&str; 7] = [
        "The site name must be at most 100 characters.",
        "Position must be left or right.",
        "Choose a PNG, JPEG or WebP image to upload.",
        "The logo must be a non-empty image of at most 512 KiB.",
        "Unsupported image. Upload a raster PNG, JPEG or WebP file — SVG is not accepted.",
        "The image file is corrupt or truncated. Upload a valid PNG, JPEG or WebP image.",
        "The image dimensions exceed the 2048x2048 pixel limit.",
    ];
    let messages: [(&str, [&str; 7]); 4] = [
        ("en", en_messages),
        (
            "fr",
            [
                "Le nom du site doit comporter au maximum 100 caractères.",
                "La position doit être gauche ou droite.",
                "Choisissez une image PNG, JPEG ou WebP à téléverser.",
                "Le logo doit être une image non vide de 512 Kio maximum.",
                "Image non prise en charge. Téléversez un fichier matriciel PNG, JPEG ou WebP — le SVG n&#39;est pas accepté.",
                "Le fichier image est corrompu ou tronqué. Téléversez une image PNG, JPEG ou WebP valide.",
                "Les dimensions de l&#39;image dépassent la limite de 2048x2048 pixels.",
            ],
        ),
        (
            "de",
            [
                "Der Website-Name darf höchstens 100 Zeichen haben.",
                "Die Position muss links oder rechts sein.",
                "Wählen Sie ein PNG-, JPEG- oder WebP-Bild zum Hochladen aus.",
                "Das Logo muss ein nicht leeres Bild von höchstens 512 KiB sein.",
                "Nicht unterstütztes Bild. Laden Sie eine Rasterdatei (PNG, JPEG oder WebP) hoch — SVG wird nicht akzeptiert.",
                "Die Bilddatei ist beschädigt oder abgeschnitten. Laden Sie ein gültiges PNG-, JPEG- oder WebP-Bild hoch.",
                "Die Bildabmessungen überschreiten das Limit von 2048x2048 Pixeln.",
            ],
        ),
        (
            "es",
            [
                "El nombre del sitio debe tener como máximo 100 caracteres.",
                "La posición debe ser izquierda o derecha.",
                "Elige una imagen PNG, JPEG o WebP para subir.",
                "El logotipo debe ser una imagen no vacía de como máximo 512 KiB.",
                "Imagen no compatible. Sube un archivo raster PNG, JPEG o WebP — los archivos SVG no se aceptan.",
                "El archivo de imagen está dañado o truncado. Sube una imagen PNG, JPEG o WebP válida.",
                "Las dimensiones de la imagen superan el límite de 2048x2048 píxeles.",
            ],
        ),
    ];
    for (lang, expected) in messages {
        let cookie = format!("{session}; bookie_lang={lang}");
        for (i, ((what, scenario), message)) in
            scenarios.iter().zip(expected.iter().copied()).enumerate()
        {
            let before = branding_row(&store).await;
            let (status, body) = match scenario {
                BrandingScenario::Form(path, fields) => {
                    let response = admin_request(
                        &app,
                        "POST",
                        path,
                        Some(&format!("csrf={csrf}&{fields}")),
                        Some(&cookie),
                    )
                    .await;
                    (response.status, response.body)
                }
                BrandingScenario::Upload(filename, data) => {
                    let boundary = "bookietestboundary";
                    let body = multipart_body(
                        boundary,
                        &[
                            ("csrf", None, csrf.as_bytes()),
                            ("logo", Some(*filename), data.as_slice()),
                        ],
                    );
                    post_multipart(
                        &app,
                        "/admin/branding/logo",
                        &format!("multipart/form-data; boundary={boundary}"),
                        body,
                        &cookie,
                    )
                    .await
                }
                BrandingScenario::MissingLogo => {
                    let boundary = "bookietestboundary";
                    let body = multipart_body(boundary, &[("csrf", None, csrf.as_bytes())]);
                    post_multipart(
                        &app,
                        "/admin/branding/logo",
                        &format!("multipart/form-data; boundary={boundary}"),
                        body,
                        &cookie,
                    )
                    .await
                }
            };
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{what} {lang}");
            // The session locale drove the render.
            assert!(
                body.contains(&format!("<html lang=\"{lang}\"")),
                "locale {lang}"
            );
            assert!(
                body.contains(message),
                "error message {message:?} {lang} ({what})"
            );
            // No English copy leaks into the translated catalogues.
            if lang != "en" {
                assert!(
                    !body.contains(en_messages[i]),
                    "no EN leak {:?} {lang} ({what})",
                    en_messages[i]
                );
            }
            // The rejected POST wrote nothing.
            let after = branding_row(&store).await;
            assert_eq!(before, after, "DB changed by rejected POST {what} {lang}");
        }
    }

    // The CSRF gate is untouched: the same POSTs with a forged token are
    // still refused with 403 before any validation, and write nothing.
    let before = branding_row(&store).await;
    let forged_form = admin_request(
        &app,
        "POST",
        "/admin/branding/position",
        Some("csrf=forged&position=middle"),
        Some(&format!("{session}; bookie_lang=fr")),
    )
    .await;
    assert_eq!(forged_form.status, StatusCode::FORBIDDEN);
    let boundary = "bookietestboundary";
    let forged_upload = multipart_body(
        boundary,
        &[
            ("csrf", None, b"forged".as_slice()),
            ("logo", Some("logo.svg"), SVG),
        ],
    );
    let (forged_status, _) = post_multipart(
        &app,
        "/admin/branding/logo",
        &format!("multipart/form-data; boundary={boundary}"),
        forged_upload,
        &format!("{session}; bookie_lang=fr"),
    )
    .await;
    assert_eq!(forged_status, StatusCode::FORBIDDEN);
    let after = branding_row(&store).await;
    assert_eq!(before, after, "DB changed by forged-CSRF POST");
}

// ---------------------------------------------------------------------------
// Calendars handler-made validation error (i18n lot)
// ---------------------------------------------------------------------------

/// Full contents of the calendar_connections table, for the unchanged-DB
/// assertions around rejected calendar POSTs.
async fn calendar_connections_table(
    store: &bookie::db::Store,
) -> Vec<(i64, String, String, Option<Vec<u8>>, i64, i64)> {
    sqlx::query_as(
        "SELECT id, base_url, username, password_bytes, enabled, allow_private FROM calendar_connections ORDER BY id",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

/// Calendar form validation error (add + edit POSTs): the single
/// handler-made invalid-form message renders from the per-locale
/// AdminCopy table for the session locale, while the validation order,
/// the 422 status, the CSRF gate, the SSRF default-deny and the database
/// stay exactly as before — each rejected POST leaves
/// `calendar_connections` unchanged.
///
/// Every POST is genuinely authenticated (real session cookie) and
/// carries the valid CSRF token; a forged token is still refused with
/// 403. The message is asserted in each of the four locales across the
/// create route and both edit rejection paths. Every scenario fails
/// before any DNS resolution (unparseable URL, short-circuited empty
/// field, or an IP literal), so the test needs no network.
#[tokio::test]
async fn calendars_validation_error_follows_locale_with_authenticated_post() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // One existing connection row: the edit rejection path runs against
    // a real id, and its row must survive every rejected POST unchanged.
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) VALUES (?, ?, ?, 1, 0)",
    )
    .bind("https://caldav.example.com/cal/")
    .bind("host@example.com")
    .bind(b"fixture-secret".to_vec())
    .execute(store.pool())
    .await
    .unwrap();
    let (cal_id,): (i64,) = sqlx::query_as("SELECT id FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let app = router_for(store.clone(), cfg);
    let (session, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // The rejection scenarios, identical in every locale — only the
    // rendered message changes. Each tuple is (path, form fields after
    // the CSRF token).
    let scenarios: [(String, &str); 6] = [
        (
            "/admin/calendars".to_string(),
            "base_url=notaurl&username=host&password=secret",
        ),
        (
            "/admin/calendars".to_string(),
            "base_url=https://8.8.8.8/dav&username=&password=secret",
        ),
        (
            "/admin/calendars".to_string(),
            "base_url=https://8.8.8.8/dav&username=host&password=",
        ),
        // Private host without the explicit opt-in: the SSRF
        // default-deny still rejects it (IP literal, no DNS needed).
        (
            "/admin/calendars".to_string(),
            "base_url=https://127.0.0.1/dav&username=host&password=secret",
        ),
        (
            format!("/admin/calendars/{cal_id}/edit"),
            "base_url=notaurl&username=host&password=secret",
        ),
        // Blank password on a missing row: the password lookup finds
        // nothing to fall back to (public IP literal, no DNS needed).
        (
            "/admin/calendars/999999/edit".to_string(),
            "base_url=https://8.8.8.8/dav&username=host&password=",
        ),
    ];
    let messages: [(&str, &str); 4] = [
        (
            "en",
            "Enter a valid CalDAV URL, username, and password. Private hosts require explicit permission.",
        ),
        (
            "fr",
            "Saisissez une URL CalDAV, un identifiant et un mot de passe valides. Les hôtes privés nécessitent une autorisation explicite.",
        ),
        (
            "de",
            "Geben Sie eine gültige CalDAV-URL, einen Benutzernamen und ein Passwort ein. Private Hosts erfordern eine ausdrückliche Erlaubnis.",
        ),
        (
            "es",
            "Introduce una URL de CalDAV, un nombre de usuario y una contraseña válidos. Los hosts privados requieren un permiso explícito.",
        ),
    ];
    let en_message = messages[0].1;
    for (lang, message) in messages {
        let cookie = format!("{session}; bookie_lang={lang}");
        for (path, fields) in &scenarios {
            let before = calendar_connections_table(&store).await;
            let response = admin_request(
                &app,
                "POST",
                path,
                Some(&format!("csrf={csrf}&{fields}")),
                Some(&cookie),
            )
            .await;
            assert_eq!(
                response.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{path} {lang}"
            );
            // The session locale drove the render.
            assert!(
                response.body.contains(&format!("<html lang=\"{lang}\"")),
                "locale {lang}"
            );
            assert!(
                response.body.contains(message),
                "error message {message:?} {lang} ({path})"
            );
            // No English copy leaks into the translated catalogues.
            if lang != "en" {
                assert!(
                    !response.body.contains(en_message),
                    "no EN leak {lang} ({path})"
                );
            }
            // The rejected POST wrote nothing.
            let after = calendar_connections_table(&store).await;
            assert_eq!(before, after, "DB changed by rejected POST {path} {lang}");
        }
    }

    // The CSRF gate is untouched: the same POST with a forged token is
    // still refused with 403 before any validation, and writes nothing.
    let before = calendar_connections_table(&store).await;
    let forged = admin_request(
        &app,
        "POST",
        "/admin/calendars",
        Some("csrf=forged&base_url=notaurl&username=host&password=secret"),
        Some(&format!("{session}; bookie_lang=fr")),
    )
    .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let after = calendar_connections_table(&store).await;
    assert_eq!(before, after, "DB changed by forged-CSRF POST");
}

// ---------------------------------------------------------------------------
// Event types handler-made validation errors (i18n lot)
// ---------------------------------------------------------------------------

/// Full contents of the event_types table, for the unchanged-DB
/// assertions around rejected event-type POSTs.
#[derive(Debug, PartialEq, sqlx::FromRow)]
struct EventTypeSnapshot {
    id: i64,
    slug: String,
    title: String,
    description: String,
    duration_min: i64,
    slot_increment_min: i64,
    buffer_before_min: i64,
    buffer_after_min: i64,
    min_notice_min: i64,
    booking_window_days: i64,
    video_mode: String,
    jitsi_host: Option<String>,
    video_url_template: Option<String>,
    active: i64,
}

async fn event_types_table(store: &bookie::db::Store) -> Vec<EventTypeSnapshot> {
    sqlx::query_as(
        "SELECT id, slug, title, description, duration_min, slot_increment_min, \
         buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template, active FROM event_types ORDER BY id",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

/// Event-type form validation errors (create + edit POSTs): every
/// handler-made error message renders from the per-locale AdminCopy
/// table for the session locale, while the validation order, the 422
/// status, the CSRF gate and the database stay exactly as before — each
/// rejected POST leaves `event_types` unchanged.
///
/// Every POST is genuinely authenticated (real session cookie) and
/// carries the valid CSRF token; a forged token is still refused with
/// 403. Each of the five error messages is asserted in each of the four
/// locales, on the create route and on the edit route.
///
/// Assertion strings containing apostrophes or quotes are written in
/// their Askama HTML-escaped form (&#39;), matching what the page
/// actually renders.
#[tokio::test]
async fn event_types_validation_errors_follow_locale_with_authenticated_post() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // The seeded config carries one event type (slug "30min"). A second
    // row (slug "60min") gives the edit route a slug to collide with;
    // both rows must survive every rejected POST unchanged.
    sqlx::query(
        "INSERT INTO event_types (slug, title, duration_min, slot_increment_min) \
         VALUES ('60min', 'Hour Long', 60, 15)",
    )
    .execute(store.pool())
    .await
    .unwrap();
    let (thirty_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let app = router_for(store.clone(), cfg);
    let (session, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // The six rejection scenarios, identical in every locale — only the
    // rendered message changes. Each tuple is (path, form fields after
    // the CSRF token, index into the per-locale message tables below).
    let scenarios: [(String, &str, usize); 6] = [
        // Blank title: the required-fields gate fires first.
        (
            "/admin/event_types".to_string(),
            "slug=newslot&title=&duration_min=30&slot_increment_min=15",
            0,
        ),
        // Rule field that is not a whole number.
        (
            "/admin/event_types".to_string(),
            "slug=newslot&title=New&duration_min=30&slot_increment_min=15&buffer_before_min=abc",
            1,
        ),
        // Negative rule field.
        (
            "/admin/event_types".to_string(),
            "slug=newslot&title=New&duration_min=30&slot_increment_min=15&min_notice_min=-5",
            2,
        ),
        // Video mode outside the locked vocabulary.
        (
            "/admin/event_types".to_string(),
            "slug=newslot&title=New&duration_min=30&slot_increment_min=15&video_mode=zoom",
            3,
        ),
        // Create whose slug collides with the seeded "30min" row.
        (
            "/admin/event_types".to_string(),
            "slug=30min&title=New&duration_min=30&slot_increment_min=15",
            4,
        ),
        // Edit whose slug collides with the "60min" row.
        (
            format!("/admin/event_types/{thirty_id}/edit"),
            "slug=60min&title=Thirty&duration_min=30&slot_increment_min=15",
            4,
        ),
    ];
    let messages: [(&str, [&str; 5]); 4] = [
        (
            "en",
            [
                "Invalid event type: a valid slug, title, duration and slot increment are required.",
                "Invalid event type: rule fields must be whole numbers.",
                "Invalid event type: rule fields must be zero or greater.",
                "Invalid event type: video mode must be &#39;jitsi&#39;, &#39;custom&#39;, &#39;kmeet&#39; or &#39;none&#39;.",
                "That slug is already taken.",
            ],
        ),
        (
            "fr",
            [
                "Type d&#39;événement invalide : un slug valide, un titre, une durée et un incrément de créneau sont requis.",
                "Type d&#39;événement invalide : les champs de règle doivent être des nombres entiers.",
                "Type d&#39;événement invalide : les champs de règle doivent être supérieurs ou égaux à zéro.",
                "Type d&#39;événement invalide : le mode vidéo doit être &#39;jitsi&#39;, &#39;custom&#39;, &#39;kmeet&#39; ou &#39;none&#39;.",
                "Ce slug est déjà utilisé.",
            ],
        ),
        (
            "de",
            [
                "Ungültiger Termintyp: Ein gültiger Slug, ein Titel, eine Dauer und ein Slot-Inkrement sind erforderlich.",
                "Ungültiger Termintyp: Die Regelfelder müssen ganze Zahlen sein.",
                "Ungültiger Termintyp: Die Regelfelder müssen null oder größer sein.",
                "Ungültiger Termintyp: Der Video-Modus muss &#39;jitsi&#39;, &#39;custom&#39;, &#39;kmeet&#39; oder &#39;none&#39; sein.",
                "Dieser Slug ist bereits vergeben.",
            ],
        ),
        (
            "es",
            [
                "Tipo de evento no válido: se requieren un slug válido, un título, una duración y un incremento de franja.",
                "Tipo de evento no válido: los campos de regla deben ser números enteros.",
                "Tipo de evento no válido: los campos de regla deben ser cero o mayores.",
                "Tipo de evento no válido: el modo de video debe ser &#39;jitsi&#39;, &#39;custom&#39;, &#39;kmeet&#39; o &#39;none&#39;.",
                "Ese slug ya está en uso.",
            ],
        ),
    ];
    let en_messages = messages[0].1;
    for (lang, expected) in messages {
        let cookie = format!("{session}; bookie_lang={lang}");
        for (path, fields, index) in &scenarios {
            let message = expected[*index];
            let before = event_types_table(&store).await;
            let response = admin_request(
                &app,
                "POST",
                path,
                Some(&format!("csrf={csrf}&{fields}")),
                Some(&cookie),
            )
            .await;
            assert_eq!(
                response.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{path} {lang}"
            );
            // The session locale drove the render.
            assert!(
                response.body.contains(&format!("<html lang=\"{lang}\"")),
                "locale {lang}"
            );
            assert!(
                response.body.contains(message),
                "error message {message:?} {lang} ({path})"
            );
            // No English copy leaks into the translated catalogues.
            if lang != "en" {
                assert!(
                    !response.body.contains(en_messages[*index]),
                    "no EN leak {lang} ({path})"
                );
            }
            // The rejected POST wrote nothing.
            let after = event_types_table(&store).await;
            assert_eq!(before, after, "DB changed by rejected POST {path} {lang}");
        }
    }

    // The CSRF gate is untouched: the same POST with a forged token is
    // still refused with 403 before any validation, and writes nothing.
    let before = event_types_table(&store).await;
    let forged = admin_request(
        &app,
        "POST",
        "/admin/event_types",
        Some("csrf=forged&slug=newslot&title=New&duration_min=30&slot_increment_min=15"),
        Some(&format!("{session}; bookie_lang=fr")),
    )
    .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let after = event_types_table(&store).await;
    assert_eq!(before, after, "DB changed by forged-CSRF POST");
}
