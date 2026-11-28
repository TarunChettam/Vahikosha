//! Phone sync end to end: Tally parties and stock reach phones by cursor, visit notes come up
//! exactly once however often a phone resends, edits merge field by field with conflicts kept
//! for a person, files arrive in resumable pieces, and a day of offline work with dropped
//! connections ends with nothing lost and nothing doubled.

mod common;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::fake_tally::{FakeTally, Flavor, line};
use common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

struct World {
    h: Harness,
    ws: String,
    owner: String,
    ravi: String,
    sita: String,
    t: FakeTally,
}

async fn world() -> World {
    let h = Harness::new();
    let mut dev = Device::new();
    let s = h.setup(&mut dev).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&dev).await;
    let (_, ravi) = h
        .phone_user(&owner, &ws, "ravi", "Ravi Sales", "salesperson")
        .await;
    let (_, sita) = h
        .phone_user(&owner, &ws, "sita", "Sita Sales", "salesperson")
        .await;
    let t = FakeTally::start(Flavor::Prime).await;
    t.with(|m| {
        m.add_master("GROUP", "Sundry Debtors", "&#4; Primary");
        m.add_master("GROUP", "Sundry Creditors", "&#4; Primary");
        m.add_master("GROUP", "North Retail", "Sundry Debtors");
        m.add_master("GROUP", "Sales Accounts", "&#4; Primary");
        m.add_master("UNIT", "Nos", "");
        m.add_master("STOCKGROUP", "Fans", "");
        m.add_master("STOCKITEM", "Ceiling Fan", "Fans").closing = "-17000.00".into();
        m.add_master("LEDGER", "Ganesh Agencies", "Sundry Debtors")
            .closing = "-59000.00".into();
        m.add_master("LEDGER", "Lakshmi Stores", "North Retail")
            .closing = "-1200.00".into();
        m.add_master("LEDGER", "Kaveri Cables", "Sundry Creditors")
            .closing = "4000.00".into();
        m.add_master("LEDGER", "Sales", "Sales Accounts");
        m.add_master("LEDGER", "Cash", "Cash-in-Hand");
        m.add_master("VOUCHERTYPE", "Sales", "");
        m.add_voucher(
            "2024-11-05",
            "Sales",
            "S-1",
            Some("Ganesh Agencies"),
            vec![
                line("Ganesh Agencies", "-59000.00", None),
                line("Sales", "59000.00", None),
            ],
            vec![],
        );
    });
    let (st, v) = h
        .call(Method::PUT, &format!("/w/{ws}/tally/settings"), Some(&owner), Some(json!({
            "host": "127.0.0.1", "port": t.port, "company_name": "Demo Traders", "company_guid": "co-guid-1",
            "enabled": false, "interval_s": 300, "stale_after_s": 86400, "full_check_hour": 2
        })))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let w = World {
        h,
        ws,
        owner,
        ravi,
        sita,
        t,
    };
    tally_sync(&w, false).await;
    w
}

async fn tally_sync(w: &World, full: bool) {
    let (st, v) =
        w.h.post(
            &format!("/w/{}/tally/sync", w.ws),
            Some(&w.owner),
            json!({ "full": full }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let id = v["run_id"].as_str().unwrap().to_string();
    for _ in 0..200 {
        let (_, r) = w.h.get(&format!("/w/{}/tally/runs", w.ws), &w.owner).await;
        let run = r["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id.as_str())
            .cloned()
            .unwrap();
        if run["status"] != "running" {
            assert_eq!(run["status"], "ok", "{run}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("sync did not finish");
}

/// Pull everything after `cursor`, in pages of `page`. Returns the changes and the new cursor.
async fn pull_all(w: &World, token: &str, mut cursor: i64, page: i64) -> (Vec<Value>, i64) {
    let mut out = vec![];
    loop {
        let (st, v) =
            w.h.get(
                &format!("/w/{}/sync/pull?cursor={cursor}&limit={page}", w.ws),
                token,
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        out.extend(v["changes"].as_array().unwrap().iter().cloned());
        assert!(
            v["cursor"].as_i64().unwrap() >= cursor,
            "the cursor never goes back"
        );
        cursor = v["cursor"].as_i64().unwrap();
        if v["more"] == false {
            return (out, cursor);
        }
    }
}

/// Apply pulled changes to a phone's copy: (entity, id) -> body.
fn apply(copy: &mut HashMap<(String, String), Value>, changes: &[Value]) {
    for c in changes {
        let key = (
            c["entity"].as_str().unwrap().to_string(),
            c["id"].as_str().unwrap().to_string(),
        );
        if c["op"] == "delete" {
            copy.remove(&key);
        } else {
            copy.insert(key, c["body"].clone());
        }
    }
}

fn names(copy: &HashMap<(String, String), Value>, entity: &str) -> Vec<String> {
    let mut v: Vec<String> = copy
        .iter()
        .filter(|((e, _), _)| e == entity)
        .map(|(_, b)| b["name"].as_str().unwrap_or_default().to_string())
        .collect();
    v.sort();
    v
}

async fn push(w: &World, token: &str, ops: Value) -> Vec<Value> {
    let (st, v) =
        w.h.post(
            &format!("/w/{}/sync/push", w.ws),
            Some(token),
            json!({ "ops": ops }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["results"].as_array().unwrap().clone()
}

fn new_note(op: &str, id: &str, party: &str, note: &str) -> Value {
    json!({ "op_id": op, "entity": "visit_note", "entity_id": id, "kind": "create", "made_at": 1_732_000_000_000i64,
        "fields": { "party_name": party, "note": note, "visited_at": 1_732_000_000_000i64, "lat": 12.97, "lng": 77.59 } })
}

#[tokio::test]
async fn tally_parties_and_stock_reach_phones_and_follow_changes() {
    let w = world().await;
    let mut copy = HashMap::new();
    let (ch, cursor) = pull_all(&w, &w.ravi, 0, 2).await;
    apply(&mut copy, &ch);
    // Debtors (also a sub-group) and creditors, not Sales or Cash.
    assert_eq!(
        names(&copy, "party"),
        ["Ganesh Agencies", "Kaveri Cables", "Lakshmi Stores"]
    );
    assert_eq!(names(&copy, "stock_item"), ["Ceiling Fan"]);
    let ganesh = copy
        .iter()
        .find(|(_, b)| b["name"] == "Ganesh Agencies")
        .unwrap()
        .1;
    assert_eq!(ganesh["closing_paise"], -5_900_000);

    // Nothing moved: nothing to pull.
    tally_sync(&w, false).await;
    let (ch, cursor2) = pull_all(&w, &w.ravi, cursor, 50).await;
    assert!(ch.is_empty(), "{ch:?}");
    assert_eq!(cursor2, cursor);

    // A rename and a deletion in Tally reach the phone.
    w.t.with(|m| {
        m.rename("Lakshmi Stores", "Lakshmi Stores (Old Market)");
        m.master("Kaveri Cables").deleted = true;
    });
    tally_sync(&w, true).await;
    let (ch, _) = pull_all(&w, &w.ravi, cursor, 50).await;
    apply(&mut copy, &ch);
    assert_eq!(
        names(&copy, "party"),
        ["Ganesh Agencies", "Lakshmi Stores (Old Market)"]
    );

    // A new phone starting from zero gets the same copy, without the history.
    let mut fresh = HashMap::new();
    let (ch, _) = pull_all(&w, &w.sita, 0, 1).await;
    assert!(
        ch.iter()
            .all(|c| c["op"] == "upsert" || c["entity"] == "party")
    );
    apply(&mut fresh, &ch);
    assert_eq!(names(&fresh, "party"), names(&copy, "party"));
}

#[tokio::test]
async fn visit_notes_apply_exactly_once_and_stay_with_their_owner() {
    let w = world().await;
    let op = new_note(
        "op-1",
        "note-1",
        "Ganesh Agencies",
        "Asked for 20 fans next week",
    );
    let r = push(&w, &w.ravi, json!([op.clone()])).await;
    assert_eq!(r[0]["status"], "applied", "{r:?}");
    // The answer was lost; the phone sends it again, twice at once.
    let (a, b) = tokio::join!(
        push(&w, &w.ravi, json!([op.clone()])),
        push(&w, &w.ravi, json!([op.clone()]))
    );
    for x in [&a[0], &b[0]] {
        assert_eq!(x["status"], "applied");
        assert_eq!(x["repeat"], true);
    }
    let (_, list) = w.h.get(&format!("/w/{}/visit-notes", w.ws), &w.owner).await;
    assert_eq!(list["visit_notes"].as_array().unwrap().len(), 1);
    assert_eq!(list["visit_notes"][0]["by"], "Ravi Sales");

    // Another device cannot reuse the change ID.
    let r = push(
        &w,
        &w.sita,
        json!([new_note("op-1", "note-x", "Ganesh Agencies", "copy")]),
    )
    .await;
    assert_eq!(r[0]["error"], "op_id_taken");

    // Ravi sees his note on pull; Sita (own scope) does not; the owner sees all.
    let (ch, _) = pull_all(&w, &w.ravi, 0, 100).await;
    assert_eq!(ch.iter().filter(|c| c["entity"] == "visit_note").count(), 1);
    let (ch, _) = pull_all(&w, &w.sita, 0, 100).await;
    assert_eq!(ch.iter().filter(|c| c["entity"] == "visit_note").count(), 0);
    let (_, l) = w.h.get(&format!("/w/{}/visit-notes", w.ws), &w.sita).await;
    assert_eq!(l["visit_notes"].as_array().unwrap().len(), 0);

    // Sita cannot change Ravi's note; bad input is refused without stopping the batch.
    let r = push(&w, &w.sita, json!([
        { "op_id": "s-1", "entity": "visit_note", "entity_id": "note-1", "kind": "update",
          "fields": { "note": "changed" }, "base": { "note": "Asked for 20 fans next week" } },
        { "op_id": "s-2", "entity": "visit_note", "entity_id": "note-s", "kind": "create",
          "fields": { "party_name": "Ganesh Agencies", "note": "" , "visited_at": 1_732_000_000_000i64 } },
        { "op_id": "s-3", "entity": "visit_note", "entity_id": "note-s", "kind": "create",
          "fields": { "party_name": "Ganesh Agencies", "note": "Fine", "visited_at": 1_732_000_000_000i64, "rating": 5 } },
        { "op_id": "s-4", "entity": "party", "entity_id": "x", "kind": "create", "fields": {} },
        new_note("s-5", "note-s", "Lakshmi Stores", "Shop closed, come back Monday"),
    ])).await;
    assert_eq!(r[0]["error"], "forbidden");
    assert_eq!(r[1]["error"], "invalid");
    assert_eq!(r[2]["error"], "bad_field");
    assert_eq!(r[3]["error"], "unknown_entity");
    assert_eq!(r[4]["status"], "applied");
}

#[tokio::test]
async fn edits_merge_field_by_field_and_conflicts_wait_for_a_person() {
    let w = world().await;
    push(
        &w,
        &w.ravi,
        json!([new_note("c-1", "n-1", "Ganesh Agencies", "First visit")]),
    )
    .await;

    // The office corrects the note text.
    let r = push(
        &w,
        &w.owner,
        json!([{ "op_id": "o-1", "entity": "visit_note", "entity_id": "n-1", "kind": "update",
        "fields": { "note": "First visit, met the owner" }, "base": { "note": "First visit" } }]),
    )
    .await;
    assert_eq!(r[0]["status"], "applied");
    assert_eq!(r[0]["version"], 2);

    // Ravi, offline, changed the same text and added an outcome. The outcome goes in; the text
    // is kept as the office wrote it and a conflict waits.
    let r = push(
        &w,
        &w.ravi,
        json!([{ "op_id": "c-2", "entity": "visit_note", "entity_id": "n-1", "kind": "update",
        "fields": { "note": "First visit, will order Monday", "outcome": "Order expected" },
        "base": { "note": "First visit", "outcome": null } }]),
    )
    .await;
    assert_eq!(r[0]["status"], "merged", "{r:?}");
    assert_eq!(r[0]["conflicts"].as_array().unwrap().len(), 1);
    let (_, l) = w.h.get(&format!("/w/{}/visit-notes", w.ws), &w.owner).await;
    assert_eq!(l["visit_notes"][0]["note"], "First visit, met the owner");
    assert_eq!(l["visit_notes"][0]["outcome"], "Order expected");

    // Sending the same value someone already set is not a conflict.
    let r = push(
        &w,
        &w.ravi,
        json!([{ "op_id": "c-3", "entity": "visit_note", "entity_id": "n-1", "kind": "update",
        "fields": { "outcome": "Order expected" }, "base": { "outcome": null } }]),
    )
    .await;
    assert_eq!(r[0]["status"], "applied");

    let (_, c) =
        w.h.get(&format!("/w/{}/sync/conflicts", w.ws), &w.owner)
            .await;
    let list = c["conflicts"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["field"], "note");
    assert_eq!(list[0]["server_value"], "First visit, met the owner");
    assert_eq!(list[0]["device_value"], "First visit, will order Monday");
    assert_eq!(list[0]["by"], "Ravi Sales");
    // Sita cannot see or settle Ravi's conflict.
    let (_, c2) =
        w.h.get(&format!("/w/{}/sync/conflicts", w.ws), &w.sita)
            .await;
    assert_eq!(c2["conflicts"].as_array().unwrap().len(), 0);
    let id = list[0]["id"].as_str().unwrap();
    let (st, _) =
        w.h.post(
            &format!("/w/{}/sync/conflicts/{id}/resolve", w.ws),
            Some(&w.sita),
            json!({ "keep": "device" }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Ravi chooses his own text. Phones get the new state on their next pull.
    let (st, v) =
        w.h.post(
            &format!("/w/{}/sync/conflicts/{id}/resolve", w.ws),
            Some(&w.ravi),
            json!({ "keep": "device" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) =
        w.h.post(
            &format!("/w/{}/sync/conflicts/{id}/resolve", w.ws),
            Some(&w.ravi),
            json!({ "keep": "server" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "only once");
    let (ch, _) = pull_all(&w, &w.ravi, 0, 100).await;
    let note = ch.iter().find(|c| c["entity"] == "visit_note").unwrap();
    assert_eq!(note["body"]["note"], "First visit, will order Monday");
    assert_eq!(note["body"]["outcome"], "Order expected");

    // Deleting after someone else's change still deletes, and the office is told.
    push(
        &w,
        &w.owner,
        json!([{ "op_id": "o-2", "entity": "visit_note", "entity_id": "n-1", "kind": "update",
        "fields": { "outcome": "Ordered" }, "base": { "outcome": "Order expected" } }]),
    )
    .await;
    let r = push(&w, &w.ravi, json!([{ "op_id": "c-4", "entity": "visit_note", "entity_id": "n-1", "kind": "delete", "base_version": 2 }])).await;
    assert_eq!(r[0]["status"], "merged");
    let (ch, _) = pull_all(&w, &w.ravi, 0, 100).await;
    assert_eq!(
        ch.iter().find(|c| c["entity"] == "visit_note").unwrap()["op"],
        "delete"
    );
    let (_, c) =
        w.h.get(&format!("/w/{}/sync/conflicts", w.ws), &w.owner)
            .await;
    assert_eq!(c["conflicts"][0]["field"], "_deleted");
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

#[tokio::test]
async fn files_arrive_in_resumable_pieces() {
    let w = world().await;
    let photo: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
    let body = json!({ "id": "photo-1", "sha256": sha(&photo), "size": photo.len(), "mime": "image/jpeg" });
    let (st, f) =
        w.h.post(
            &format!("/w/{}/sync/files", w.ws),
            Some(&w.ravi),
            body.clone(),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{f}");
    assert_eq!(f["received"], 0);
    // A note can point at the photo before it has fully arrived; an unknown photo is refused.
    let mut n = new_note("f-1", "fn-1", "Ganesh Agencies", "Photo of the shelf");
    n["fields"]["photo_ids"] = json!(["photo-1"]);
    let mut bad = new_note("f-2", "fn-2", "Ganesh Agencies", "x");
    bad["fields"]["photo_ids"] = json!(["nope"]);
    let r = push(&w, &w.ravi, json!([n, bad])).await;
    assert_eq!(
        (r[0]["status"].as_str(), r[1]["error"].as_str()),
        (Some("applied"), Some("invalid"))
    );

    let base = format!("/w/{}/sync/files/photo-1", w.ws);
    let (st, f) =
        w.h.put_bytes(
            &format!("{base}?offset=0"),
            &w.ravi,
            photo[..400_000].to_vec(),
        )
        .await;
    assert_eq!(
        (st, f["received"].as_i64()),
        (StatusCode::OK, Some(400_000))
    );
    // The answer was lost and the phone resends the same piece: told where to resume.
    let (st, f) =
        w.h.put_bytes(
            &format!("{base}?offset=0"),
            &w.ravi,
            photo[..400_000].to_vec(),
        )
        .await;
    assert_eq!(
        (st, f["received"].as_i64()),
        (StatusCode::CONFLICT, Some(400_000))
    );
    // After a restart the phone asks, then sends the rest.
    let (_, s) =
        w.h.post(
            &format!("/w/{}/sync/files", w.ws),
            Some(&w.ravi),
            body.clone(),
        )
        .await;
    assert_eq!(s["received"], 400_000);
    let (st, _) =
        w.h.put_bytes(
            &format!("{base}?offset=400000"),
            &w.sita,
            photo[400_000..].to_vec(),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "only the sending phone continues a file"
    );
    let (st, f) =
        w.h.put_bytes(
            &format!("{base}?offset=400000"),
            &w.ravi,
            photo[400_000..].to_vec(),
        )
        .await;
    assert_eq!(
        (st, f["status"].as_str()),
        (StatusCode::OK, Some("complete")),
        "{f}"
    );
    let (st, f) =
        w.h.put_bytes(&format!("{base}?offset=0"), &w.ravi, photo[..10].to_vec())
            .await;
    assert_eq!(
        (st, f["status"].as_str()),
        (StatusCode::OK, Some("complete")),
        "finished files stay finished"
    );
    let (st, got) = w.h.get_bytes(&format!("{base}/content"), &w.owner).await;
    assert_eq!((st, got == photo), (StatusCode::OK, true));
    let on_disk = std::fs::read(w.h.dir.path().join("files").join(&w.ws).join("photo-1")).unwrap();
    assert!(
        !on_disk.windows(64).any(|x| x == &photo[1000..1064]),
        "photos are encrypted at rest"
    );

    // Backups carry the finished photo (encrypted, as stored).
    let (st, b) =
        w.h.post(&format!("/w/{}/backups", w.ws), Some(&w.owner), json!({}))
            .await;
    assert_eq!(st, StatusCode::OK, "{b}");
    let in_backup = std::fs::read_dir(w.h.dir.path().join("backups"))
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| e.path().join("files").join(&w.ws).join("photo-1").is_file());
    assert!(in_backup, "the photo is in the backup");

    // A file damaged on the way is refused and starts again.
    let doc = b"%PDF-1.4 not really".to_vec();
    w.h.post(
        &format!("/w/{}/sync/files", w.ws),
        Some(&w.ravi),
        json!({ "id": "doc-1", "sha256": sha(&doc), "size": doc.len(), "mime": "application/pdf" }),
    )
    .await;
    let mut broken = doc.clone();
    broken[3] ^= 1;
    let (st, _) =
        w.h.put_bytes(
            &format!("/w/{}/sync/files/doc-1?offset=0", w.ws),
            &w.ravi,
            broken,
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, s) =
        w.h.get(&format!("/w/{}/sync/files/doc-1", w.ws), &w.ravi)
            .await;
    assert_eq!(
        (s["received"].as_i64(), s["status"].as_str()),
        (Some(0), Some("partial"))
    );

    // Same id, different file: refused. Wrong type or size: refused.
    let (st, _) =
        w.h.post(
            &format!("/w/{}/sync/files", w.ws),
            Some(&w.ravi),
            json!({ "id": "photo-1", "sha256": sha(b"x"), "size": 1, "mime": "image/jpeg" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = w.h.post(&format!("/w/{}/sync/files", w.ws), Some(&w.ravi), json!({ "id": "e", "sha256": sha(b"x"), "size": 1, "mime": "application/x-msdownload" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

/// A small, repeatable random source so the test is the same every run.
struct Rng(u64);
impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

#[tokio::test]
async fn a_day_offline_with_dropped_connections_loses_and_doubles_nothing() {
    let w = world().await;
    let mut rng = Rng(0x5eed_1234_abcd);
    // 500 notes made offline, 60 with a photo; then edits to 100 of them.
    let mut outbox: Vec<Value> = (0..500)
        .map(|i| {
            new_note(
                &format!("day-{i}"),
                &format!("dn-{i}"),
                "Ganesh Agencies",
                &format!("Visit {i}"),
            )
        })
        .collect();
    for i in 0..100 {
        outbox.push(json!({ "op_id": format!("edit-{i}"), "entity": "visit_note", "entity_id": format!("dn-{}", i * 5),
            "kind": "update", "fields": { "outcome": format!("Outcome {i}") }, "base": { "outcome": null } }));
    }
    let mut photos = HashMap::new();
    for i in 0..60 {
        let bytes: Vec<u8> = (0..(20_000 + i * 1000))
            .map(|x| ((x * 7 + i) % 256) as u8)
            .collect();
        let id = format!("dp-{i}");
        w.h.post(
            &format!("/w/{}/sync/files", w.ws),
            Some(&w.ravi),
            json!({ "id": id, "sha256": sha(&bytes), "size": bytes.len(), "mime": "image/jpeg" }),
        )
        .await;
        photos.insert(id, bytes);
    }
    for i in 0..60 {
        outbox[i * 8]["fields"]["photo_ids"] = json!([format!("dp-{i}")]);
    }

    // Back in signal, badly: batches of random size; a third of answers are lost (the phone
    // keeps the batch and sends it again), and some batches go twice at once.
    let mut confirmed: HashSet<String> = HashSet::new();
    let mut pos = 0;
    let mut sends = 0;
    while pos < outbox.len() {
        let size = 1 + rng.next(40) as usize;
        let batch: Vec<Value> = outbox[pos..(pos + size).min(outbox.len())].to_vec();
        sends += 1;
        let results = if rng.next(5) == 0 {
            let (a, _) = tokio::join!(
                push(&w, &w.ravi, json!(batch.clone())),
                push(&w, &w.ravi, json!(batch.clone()))
            );
            a
        } else {
            push(&w, &w.ravi, json!(batch.clone())).await
        };
        if rng.next(3) == 0 {
            continue; // answer lost: send the same batch again
        }
        for r in &results {
            assert_ne!(r["status"], "rejected", "{r}");
            confirmed.insert(r["op_id"].as_str().unwrap().to_string());
        }
        pos += batch.len();
    }
    assert!(sends > 20);
    assert_eq!(confirmed.len(), 600);

    // Photos in pieces of up to 8 KB with dropped pieces and restarts.
    for (id, bytes) in &photos {
        let mut offset = 0usize;
        while offset < bytes.len() {
            let end = (offset + 1 + rng.next(8192) as usize).min(bytes.len());
            let path = format!("/w/{}/sync/files/{id}?offset={offset}", w.ws);
            let (st, f) =
                w.h.put_bytes(&path, &w.ravi, bytes[offset..end].to_vec())
                    .await;
            if rng.next(4) == 0 {
                // Answer lost: ask where to resume.
                let (_, s) =
                    w.h.get(&format!("/w/{}/sync/files/{id}", w.ws), &w.ravi)
                        .await;
                offset = s["received"].as_u64().unwrap() as usize;
                continue;
            }
            assert!(
                st == StatusCode::OK || st == StatusCode::CONFLICT,
                "{st} {f}"
            );
            offset = f["received"].as_u64().unwrap() as usize;
        }
        let (_, s) =
            w.h.get(&format!("/w/{}/sync/files/{id}", w.ws), &w.ravi)
                .await;
        assert_eq!(s["status"], "complete", "{id}");
        let (_, stored) =
            w.h.get_bytes(&format!("/w/{}/sync/files/{id}/content", w.ws), &w.owner)
                .await;
        assert_eq!(&stored, bytes, "{id} arrived intact");
    }

    // The office has exactly 500 notes with the right edits; the phone's pull agrees.
    let mut all = vec![];
    for page in 0..2 {
        let (_, l) =
            w.h.get(
                &format!("/w/{}/visit-notes?limit=500&offset={}", w.ws, page * 500),
                &w.owner,
            )
            .await;
        all.extend(l["visit_notes"].as_array().unwrap().iter().cloned());
    }
    assert_eq!(all.len(), 500);
    let ids: HashSet<&str> = all.iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 500);
    assert_eq!(all.iter().filter(|n| n["outcome"].is_string()).count(), 100);
    assert_eq!(
        all.iter()
            .filter(|n| n["photo_ids"].as_array().unwrap().len() == 1)
            .count(),
        60
    );
    let mut copy = HashMap::new();
    let (ch, _) = pull_all(&w, &w.ravi, 0, 37).await;
    apply(&mut copy, &ch);
    assert_eq!(copy.keys().filter(|(e, _)| e == "visit_note").count(), 500);
    let (_, c) =
        w.h.get(&format!("/w/{}/sync/conflicts", w.ws), &w.owner)
            .await;
    assert_eq!(c["conflicts"].as_array().unwrap().len(), 0);
    let (_, d) =
        w.h.get(&format!("/w/{}/sync/devices", w.ws), &w.owner)
            .await;
    let phone = d["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["user"] == "Ravi Sales")
        .unwrap();
    assert_eq!(phone["ops_applied"], 600);
    assert_eq!(phone["behind"], 0);
}
