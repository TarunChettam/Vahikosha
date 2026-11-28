use serde_json::json;
use vk_store::{
    DbKey, Error, Store, StoreOptions,
    audit::{self, AuditEntry},
    clock::now_ms,
    ids::new_id,
    migrate,
};

fn key(b: u8) -> DbKey {
    DbKey::from_bytes([b; 32])
}

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        dir.path().join("office.vkdb"),
        &key(7),
        StoreOptions::default(),
    )
    .unwrap();
    (dir, store)
}

#[test]
fn creates_schema_in_wal_mode_with_foreign_keys() {
    let (_d, store) = temp_store();
    assert_eq!(store.schema_version().unwrap(), migrate::latest_version());
    store
        .write(|tx| {
            let mode: String = tx.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
            assert_eq!(mode.to_lowercase(), "wal");
            let fk: i64 = tx.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
            assert_eq!(fk, 1);
            Ok::<_, Error>(())
        })
        .unwrap();
    store.integrity_check().unwrap();
}

#[test]
fn file_is_encrypted_and_wrong_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("office.vkdb");
    drop(Store::open(&path, &key(1), StoreOptions::default()).unwrap());

    let raw = std::fs::read(&path).unwrap();
    assert!(
        !raw.starts_with(b"SQLite format 3"),
        "file must not be plain SQLite"
    );

    match Store::open(&path, &key(2), StoreOptions::default()) {
        Err(Error::WrongKeyOrNotADatabase) => {}
        Err(other) => panic!("unexpected error: {other}"),
        Ok(_) => panic!("opened with the wrong key"),
    }
    // Right key still works, and migrations are not re-applied.
    let s = Store::open(&path, &key(1), StoreOptions::default()).unwrap();
    assert_eq!(s.schema_version().unwrap(), migrate::latest_version());
}

#[test]
fn foreign_keys_are_enforced() {
    let (_d, store) = temp_store();
    let res = store.write(|tx| {
        tx.execute(
            "INSERT INTO workspace (id, organisation_id, name, created_at, updated_at) VALUES (?1, 'missing', 'X', 0, 0)",
            [new_id()],
        )?;
        Ok::<_, Error>(())
    });
    assert!(res.is_err(), "insert with a missing organisation must fail");
}

#[test]
fn failed_write_rolls_back_everything() {
    let (_d, store) = temp_store();
    let res: Result<(), Error> = store.write(|tx| {
        tx.execute(
            "INSERT INTO organisation (id, name, created_at, updated_at) VALUES (?1, 'Org', ?2, ?2)",
            rusqlite::params![new_id(), now_ms()],
        )?;
        Err(Error::Integrity("simulated failure".into()))
    });
    assert!(res.is_err());
    let n: i64 = store
        .read(|c| c.query_row("SELECT count(*) FROM organisation", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("office.vkdb");
    let s = Store::open(&path, &key(3), StoreOptions::default()).unwrap();
    s.write(|tx| {
        tx.execute(
            "INSERT INTO schema_version VALUES (9999, 'future', 'x', 0)",
            [],
        )?;
        Ok::<_, Error>(())
    })
    .unwrap();
    drop(s);
    assert!(matches!(
        Store::open(&path, &key(3), StoreOptions::default()),
        Err(Error::SchemaTooNew { found: 9999, .. })
    ));
}

#[test]
fn edited_migration_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("office.vkdb");
    let s = Store::open(&path, &key(4), StoreOptions::default()).unwrap();
    s.write(|tx| {
        tx.execute(
            "UPDATE schema_version SET checksum = 'tampered' WHERE version = 1",
            [],
        )?;
        Ok::<_, Error>(())
    })
    .unwrap();
    drop(s);
    assert!(matches!(
        Store::open(&path, &key(4), StoreOptions::default()),
        Err(Error::MigrationChanged { version: 1, .. })
    ));
}

#[test]
fn audit_log_is_append_only_and_chain_detects_tampering() {
    let (_d, store) = temp_store();
    for i in 0..5 {
        store
            .write(|tx| {
                audit::append(
                    tx,
                    &AuditEntry {
                        action: "test.event",
                        entity_type: "test",
                        entity_id: Some(&format!("e{i}")),
                        detail: json!({ "n": i }),
                        ..Default::default()
                    },
                )
            })
            .unwrap();
    }
    assert_eq!(store.read(audit::verify).unwrap(), 5);

    // Triggers block normal edits and deletes.
    assert!(
        store
            .write(|tx| Ok::<_, Error>(
                tx.execute("UPDATE audit_log SET action = 'x' WHERE seq = 2", [])?
            ))
            .is_err()
    );
    assert!(
        store
            .write(|tx| Ok::<_, Error>(tx.execute("DELETE FROM audit_log WHERE seq = 2", [])?))
            .is_err()
    );

    // Someone who drops the trigger and edits a row is still caught by the chain.
    store
        .write(|tx| {
            tx.execute_batch(
                "DROP TRIGGER audit_log_no_update;
                 UPDATE audit_log SET detail = '{\"n\":42}' WHERE seq = 3;",
            )?;
            Ok::<_, Error>(())
        })
        .unwrap();
    assert!(matches!(
        store.read(audit::verify),
        Err(Error::AuditChainBroken { seq: 3 })
    ));
}

#[test]
fn readers_work_while_a_write_is_open() {
    let (_d, store) = temp_store();
    let store = std::sync::Arc::new(store);
    let s2 = store.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
    let writer = std::thread::spawn(move || {
        s2.write(|tx| {
            tx.execute(
                "INSERT INTO organisation (id, name, created_at, updated_at) VALUES (?1, 'Held', 0, 0)",
                [new_id()],
            )?;
            started_tx.send(()).unwrap();
            finish_rx.recv().unwrap();
            Ok::<_, Error>(())
        })
        .unwrap();
    });
    started_rx.recv().unwrap();
    // The uncommitted row is invisible, and the read does not wait for the writer.
    let n: i64 = store
        .read(|c| c.query_row("SELECT count(*) FROM organisation", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 0);
    finish_tx.send(()).unwrap();
    writer.join().unwrap();
    let n: i64 = store
        .read(|c| c.query_row("SELECT count(*) FROM organisation", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn backup_is_a_verified_encrypted_copy_that_never_overwrites() {
    let (dir, store) = temp_store();
    store
        .write(|tx| {
            audit::append(
                tx,
                &AuditEntry {
                    action: "test.one",
                    entity_type: "test",
                    detail: json!({}),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    let dest = dir.path().join("copy.vkdb");
    store.backup_to(&dest, &key(7)).unwrap();
    let rep = vk_store::verify_file(&dest, &key(7)).unwrap();
    assert_eq!(rep.schema_version, migrate::latest_version());
    assert_eq!(rep.audit_entries, 1);
    // Encrypted: the wrong key cannot read it, and no plain SQLite header is present.
    assert!(matches!(
        vk_store::verify_file(&dest, &key(8)),
        Err(Error::WrongKeyOrNotADatabase)
    ));
    assert!(
        !std::fs::read(&dest)
            .unwrap()
            .starts_with(b"SQLite format 3")
    );
    // Never overwrites an existing file.
    assert!(store.backup_to(&dest, &key(7)).is_err());
    // A damaged copy is caught.
    let mut bytes = std::fs::read(&dest).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    let bad = dir.path().join("bad.vkdb");
    std::fs::write(&bad, bytes).unwrap();
    assert!(vk_store::verify_file(&bad, &key(7)).is_err());
}
