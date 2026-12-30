mod common;
use bookie::config::{CaldavSection, resolve};
use bookie::secrets::SecretString;
#[tokio::test]
async fn boot_caldav_without_key_refuses() {
    const CHILD: &str = "BOOKIE_TEST_NO_KEY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "boot_caldav_without_key_refuses", "--nocapture"])
            .env(CHILD, "1")
            .env_remove("BOOKIE_CALDAV_KEY_FILE")
            .env_remove("CREDENTIALS_DIRECTORY")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let dir = common::temp_dir("boot-no-caldav-key");
    let mut fc = common::test_file_config();
    fc.server.db_path = dir.join("bookie.db").to_string_lossy().into_owned();
    fc.caldav = vec![CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "fixture-user".into(),
        password: SecretString::new("fixture-secret".into()),
        allow_private: false,
        exclude_calendars: vec![],
    }];
    let legacy_smtp = fc.smtp.clone();
    let cfg = resolve(fc).unwrap();
    match bookie::boot_open(cfg, legacy_smtp).await {
        Ok((_store, _cfg, _smtp_manager)) => panic!("boot unexpectedly succeeded"),
        Err(bookie::BootError::Db(bookie::db::DbError::Crypto(
            bookie::crypto::CryptoError::NoKeyProvisioned,
        ))) => {}
        Err(_) => panic!("unexpected boot error"),
    }
    std::fs::remove_dir_all(dir).ok();
}
