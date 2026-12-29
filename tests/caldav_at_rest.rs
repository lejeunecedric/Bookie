mod common;
use bookie::config::CaldavSection;
use bookie::db::{Store, models};
use bookie::secrets::SecretString;
#[tokio::test]
async fn caldav_password_absent_from_sqlite_and_wal() {
    const SECRET: &[u8] = b"synthetic-only-caldav-password-7c5349";
    let dir = common::temp_dir("caldav-at-rest");
    let db = dir.join("bookie.db");
    let store = Store::connect(&db).await.unwrap();
    let conn = CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "fixture-user".into(),
        password: SecretString::new(std::str::from_utf8(SECRET).unwrap().into()),
        allow_private: false,
        exclude_calendars: vec![],
    };
    models::seed_caldav_connections(store.pool(), &[conn])
        .await
        .unwrap();
    let (blob,): (Vec<u8>,) =
        sqlx::query_as("SELECT password_bytes FROM calendar_connections WHERE username = ?")
            .bind("fixture-user")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_ne!(blob, SECRET);
    assert_eq!(bookie::crypto::decrypt_stored(&blob).unwrap(), SECRET);
    let wal = dir.join("bookie.db-wal");
    assert!(wal.exists(), "WAL required to validate this test");
    for path in [&db, &wal] {
        let bytes = std::fs::read(path).unwrap();
        assert!(
            !bytes.windows(SECRET.len()).any(|x| x == SECRET),
            "plaintext found in {}",
            path.display()
        );
    }
    drop(store);
    std::fs::remove_dir_all(dir).ok();
}
