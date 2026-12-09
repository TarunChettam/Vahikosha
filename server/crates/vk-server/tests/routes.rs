//! Phase 5c: routes (beats), daily visit plans and field visits. Route names, archive and stops
//! cut to the viewer's scope; plans made, replaced, loaded from a route without duplicates and
//! stops skipped; visits kept once on resend, location checks, distance and the far flag, late
//! offline visits audited, follow-ups from a visit, coordinates only for the person and managers,
//! the salesperson's own scope, the party's saved location, two companies in one plan. Nothing is
//! pushed to Tally.

mod common;

use axum::http::StatusCode;
use common::books_env::{Books, days_ago, today};
use serde_json::{Value, json};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn now_ms() -> i64 {
    vk_store::clock::now_ms()
}

/// Lakshmi Stores and Ganesh Agencies from the books, a salesperson who owns Lakshmi.
struct Env {
    b: Books,
    lakshmi: String,
    ganesh: String,
    spid: String,
    sp: String,
}

async fn env() -> Env {
    let b = Books::new().await;
    let lakshmi = id(&b.party("Lakshmi Stores").await);
    let ganesh = id(&b.party("Ganesh Agencies").await);
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    let (st, v) = b.patch(&format!("/parties/{lakshmi}"), &b.owner, json!({ "salesperson_id": spid })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    Env { b, lakshmi, ganesh, spid, sp }
}

fn nothing_pushed(b: &Books) {
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM tally_push", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 0, "no tally_push rows");
    assert!(b.tally.with(|m| m.requests.iter().all(|r| !r.contains("Import Data"))));
    assert!(b.h.state.0.store.read(vk_store::audit::verify).unwrap() > 0);
}

fn audit_detail(b: &Books, action: &str, entity: &str) -> Value {
    let d: String = b
        .h
        .state
        .0
        .store
        .read(|c| c.query_row("SELECT detail FROM audit_log WHERE action = ?1 AND entity_id = ?2 ORDER BY seq DESC LIMIT 1", [action, entity], |r| r.get(0)))
        .unwrap();
    serde_json::from_str(&d).unwrap()
}

async fn visit(b: &Books, token: &str, body: Value) -> Value {
    let (st, v) = b.post("/visits", token, body).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

#[tokio::test]
async fn routes_are_unique_while_live_and_stops_follow_the_viewers_scope() {
    let e = env().await;
    let b = &e.b;
    let (st, r) = b
        .post("/routes", &b.owner, json!({ "name": "Monday North", "days": ["thu", "Mon"], "assigned_to": e.spid, "stops": [e.ganesh, e.lakshmi], "notes": "Start early" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["days"], json!(["mon", "thu"]));
    assert_eq!(r["assigned_to"]["name"], "Sunil Sales");
    assert_eq!(r["stops"].as_array().unwrap().iter().map(|s| s["party"]["name"].clone()).collect::<Vec<_>>(), vec![json!("Ganesh Agencies"), json!("Lakshmi Stores")]);
    assert_eq!(r["can"], json!({ "edit": true, "archive": true, "assign": true }));
    // The same name, in any case, while the first is live.
    let (st, _) = b.post("/routes", &b.owner, json!({ "name": "monday north" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.post("/routes", &b.owner, json!({ "name": "Bad", "stops": [e.lakshmi, e.lakshmi] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = b.post("/routes", &b.owner, json!({ "name": "Bad", "days": ["someday"] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, other) = b.post("/routes", &b.owner, json!({ "name": "Unassigned beat", "stops": [e.lakshmi] })).await;
    assert_eq!(st, StatusCode::OK, "{other}");

    // The salesperson sees only the route assigned to them, and only their own party on it.
    let (st, l) = b.get("/routes", &e.sp).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!(l["routes"].as_array().unwrap().len(), 1, "{l}");
    assert_eq!(l["can_create"], false);
    let (_, mine) = b.get(&format!("/routes/{}", id(&r)), &e.sp).await;
    assert_eq!(mine["stops"].as_array().unwrap().len(), 1);
    assert_eq!(mine["stops"][0]["party"]["name"], "Lakshmi Stores");
    assert_eq!(mine["hidden_stops"], 1);
    assert_eq!(mine["can"], json!({ "edit": false, "archive": false, "assign": false }));
    let (st, _) = b.get(&format!("/routes/{}", id(&other)), &e.sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.post("/routes", &e.sp, json!({ "name": "My own" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.patch(&format!("/routes/{}", id(&r)), &e.sp, json!({ "version": r["version"], "name": "Mine" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // A collection executive's Own routes.edit is for visits, not routes.
    let (ceid, ce) = b.member("kiran", "Kiran Collects", "collection_executive").await;
    let (st, _) = b.patch(&format!("/routes/{}", id(&r)), &b.owner, json!({ "version": r["version"], "assigned_to": ceid })).await;
    assert_eq!(st, StatusCode::OK);
    let (_, r) = b.get(&format!("/routes/{}", id(&r)), &b.owner).await;
    let (st, _) = b.patch(&format!("/routes/{}", id(&r)), &ce, json!({ "version": r["version"], "name": "Mine" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Replace the stops: the old list is kept in the audit log; a stale version is refused.
    let (st, r2) = b.patch(&format!("/routes/{}", id(&r)), &b.owner, json!({ "version": r["version"], "stops": [e.lakshmi], "days": [] })).await;
    assert_eq!(st, StatusCode::OK, "{r2}");
    assert_eq!(r2["stops"].as_array().unwrap().len(), 1);
    assert_eq!(r2["days"], json!([]));
    let a = audit_detail(b, "route.changed", &id(&r));
    assert_eq!(a["old_stops"], json!([e.ganesh, e.lakshmi]));
    assert_eq!(a["new_stops"], json!([e.lakshmi]));
    let (st, _) = b.patch(&format!("/routes/{}", id(&r)), &b.owner, json!({ "version": r["version"], "name": "Again" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.patch(&format!("/routes/{}", id(&r)), &b.owner, json!({ "name": "Again" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "the version is required");

    // Archive: gone from the list, the name is free again, no more changes.
    let (st, x) = b.post(&format!("/routes/{}/archive", id(&r)), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::OK, "{x}");
    assert_eq!(x["archived"], true);
    let (st, _) = b.post(&format!("/routes/{}/archive", id(&r)), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, l) = b.get("/routes", &b.owner).await;
    assert_eq!(l["routes"].as_array().unwrap().len(), 1);
    let (_, l) = b.get("/routes?archived=1", &b.owner).await;
    assert_eq!(l["routes"].as_array().unwrap().len(), 2);
    let (st, _) = b.post("/routes", &b.owner, json!({ "name": "Monday North" })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b.patch(&format!("/routes/{}", id(&r)), &b.owner, json!({ "version": x["version"], "name": "Back" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    nothing_pushed(b);
}

#[tokio::test]
async fn plans_are_made_replaced_loaded_from_a_route_and_stops_skipped() {
    let e = env().await;
    let b = &e.b;
    let d = today();
    // The owner plans the salesperson's day; a party outside their scope is refused.
    let (st, v) = b.put("/visit-plans", &b.owner, json!({ "date": d, "person_id": e.spid, "stops": [{ "workspace_id": b.ws, "party_id": e.ganesh }] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, p) = b.put("/visit-plans", &b.owner, json!({ "date": d, "person_id": e.spid, "stops": [{ "workspace_id": b.ws, "party_id": e.lakshmi }], "notes": "Collect cheque" })).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["person"]["name"], "Sunil Sales");
    assert_eq!(p["progress"], json!({ "visited": 0, "skipped": 0, "planned": 1, "total": 1 }));
    assert_eq!(p["stops"][0]["party"]["name"], "Lakshmi Stores");
    assert_eq!(p["stops"][0]["balance_receivable_paise"], 1_180_000);
    assert_eq!(p["stops"][0]["pending_orders"], 0);
    assert_eq!(p["stops"][0]["location_set"], false);
    assert_eq!(p["stops"][0]["visits"], json!([]));
    // A second save without the version is refused (the plan already exists).
    let (st, _) = b.put("/visit-plans", &b.owner, json!({ "date": d, "person_id": e.spid, "stops": [] })).await;
    assert_eq!(st, StatusCode::CONFLICT);

    // The salesperson sees their own plan; not someone else's, and cannot plan for others.
    let (st, mine) = b.get("/visit-plans", &e.sp).await;
    assert_eq!(st, StatusCode::OK, "{mine}");
    assert_eq!((mine["id"].clone(), mine["notes"].as_str()), (p["id"].clone(), Some("Collect cheque")));
    assert_eq!(mine["stops"][0]["balance_receivable_paise"], 1_180_000, "receivables.view Own covers Lakshmi");
    let (_, ownerid) = b.h.get("/me", &b.owner).await;
    let owner_id = ownerid["user"]["id"].as_str().unwrap().to_string();
    let (st, _) = b.get(&format!("/visit-plans?person_id={owner_id}"), &e.sp).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.put("/visit-plans", &e.sp, json!({ "date": d, "person_id": owner_id, "stops": [] })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.put("/visit-plans", &e.sp, json!({ "date": days_ago(-1), "stops": [{ "workspace_id": b.ws, "party_id": e.ganesh }] })).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "not their party");
    let (st, _) = b.put("/visit-plans", &e.sp, json!({ "date": "2020-01-01", "stops": [] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "too far back");

    // Load a beat: Lakshmi is already planned, Ganesh is not the salesperson's.
    let (_, r) = b.post("/routes", &b.owner, json!({ "name": "Thursday", "assigned_to": e.spid, "stops": [e.lakshmi, e.ganesh] })).await;
    let (st, l) = b.post("/visit-plans/load-route", &e.sp, json!({ "date": d, "route_id": id(&r) })).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!(l["loaded"], json!({ "added": 0, "already_planned": 1, "not_in_scope": 1, "archived": 0 }));
    assert_eq!(l["stops"].as_array().unwrap().len(), 1);
    // The owner loads it into their own plan for tomorrow: both, once, even loaded twice.
    let tomorrow = days_ago(-1);
    let (st, l) = b.post("/visit-plans/load-route", &b.owner, json!({ "date": tomorrow, "route_id": id(&r) })).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!(l["loaded"]["added"], 2);
    assert_eq!(l["stops"][0]["route"]["name"], "Thursday");
    let (_, l) = b.post("/visit-plans/load-route", &b.owner, json!({ "date": tomorrow, "route_id": id(&r) })).await;
    assert_eq!((l["loaded"]["added"].as_i64(), l["loaded"]["already_planned"].as_i64()), (Some(0), Some(2)));
    // Replace: reorder and drop one, keeping the stop's ID.
    let ganesh_stop = l["stops"][1]["id"].clone();
    let (st, l2) = b.put("/visit-plans", &b.owner, json!({ "date": tomorrow, "version": l["version"], "stops": [{ "workspace_id": b.ws, "party_id": e.ganesh }] })).await;
    assert_eq!(st, StatusCode::OK, "{l2}");
    assert_eq!(l2["stops"].as_array().unwrap().len(), 1);
    assert_eq!(l2["stops"][0]["id"], ganesh_stop);
    assert_eq!(l2["stops"][0]["position"], 0);
    let a = audit_detail(b, "visit_plan.saved", &id(&l2));
    assert_eq!(a["old_stops"].as_array().unwrap().len(), 2);

    // Skip with a reason, then unskip.
    let stop = id(&p["stops"][0]);
    let (st, _) = b.post(&format!("/visit-plans/stops/{stop}/skip"), &e.sp, json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, s) = b.post(&format!("/visit-plans/stops/{stop}/skip"), &e.sp, json!({ "reason": "Shop shut for a wedding" })).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    assert_eq!((s["stops"][0]["status"].as_str(), s["stops"][0]["skip_reason"].as_str()), (Some("skipped"), Some("Shop shut for a wedding")));
    assert_eq!(s["progress"]["skipped"], 1);
    let (st, s) = b.post(&format!("/visit-plans/stops/{stop}/unskip"), &e.sp, json!({})).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    assert_eq!(s["stops"][0]["status"], "planned");
    // Someone else's stop is not found for the salesperson.
    let (st, _) = b.post(&format!("/visit-plans/stops/{}/skip", ganesh_stop.as_str().unwrap()), &e.sp, json!({ "reason": "x" })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // A planned visit marks the stop visited; it can no longer be skipped or taken off.
    let v = visit(b, &e.sp, json!({ "id": "visit-plan-0001", "party_id": e.lakshmi, "plan_stop_id": stop, "location_status": "denied", "outcome": "no_order" })).await;
    assert_eq!(v["plan_stop_id"], stop.as_str());
    let (_, mine) = b.get("/visit-plans", &e.sp).await;
    assert_eq!(mine["stops"][0]["status"], "visited");
    assert_eq!(mine["progress"], json!({ "visited": 1, "skipped": 0, "planned": 0, "total": 1 }));
    assert_eq!(mine["stops"][0]["visits"][0]["id"], "visit-plan-0001");
    let (st, _) = b.post(&format!("/visit-plans/stops/{stop}/skip"), &e.sp, json!({ "reason": "late" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.put("/visit-plans", &e.sp, json!({ "date": d, "version": mine["version"], "stops": [] })).await;
    assert_eq!(st, StatusCode::CONFLICT, "a visited stop stays");
    nothing_pushed(b);
}

#[tokio::test]
async fn a_visit_is_kept_once_and_its_id_belongs_to_one_person_and_party() {
    let e = env().await;
    let b = &e.b;
    let body = json!({ "id": "phone-visit-0001", "party_id": e.lakshmi, "checked_in_at": now_ms(),
        "location": { "lat": 12.3052, "lng": 76.6552, "accuracy_m": 18.5 }, "outcome": "order_taken", "note": "Wants fans" });
    let first = visit(b, &e.sp, body.clone()).await;
    assert_eq!(first["location_status"], "ok");
    assert_eq!(first["location"], json!({ "lat": 12.3052, "lng": 76.6552, "accuracy_m": 18.5 }));
    assert_eq!((first["distance_m"].clone(), first["far"].clone()), (Value::Null, Value::Null), "no shop location yet");
    assert_eq!(first["attachments"], json!([]));
    assert_eq!(first["version"], 1);
    assert_eq!(first["history"][0]["action"], "visit.checked_in");
    let again = visit(b, &e.sp, body.clone()).await;
    assert_eq!(again["id"], first["id"]);
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM visit", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 1);
    // The same ID for another party, or by someone else, is refused.
    let mut other = body.clone();
    other["party_id"] = json!(e.ganesh);
    let (st, v) = b.post("/visits", &b.owner, other).await;
    assert_eq!((st, v["message"].as_str()), (StatusCode::CONFLICT, Some("this ID is already used")));
    let (st, _) = b.post("/visits", &b.owner, body).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // Reserved and malformed IDs.
    let (st, _) = b.post("/visits", &e.sp, json!({ "id": "offline-pack", "party_id": e.lakshmi, "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = b.post("/visits", &e.sp, json!({ "id": "a b", "party_id": e.lakshmi, "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    nothing_pushed(b);
}

#[tokio::test]
async fn locations_are_checked_and_far_visits_are_flagged() {
    let e = env().await;
    let b = &e.b;
    let bad = [
        json!({ "party_id": e.lakshmi }),
        json!({ "party_id": e.lakshmi, "location_status": "ok" }),
        json!({ "party_id": e.lakshmi, "location_status": "denied", "location": { "lat": 1.0, "lng": 1.0, "accuracy_m": 5.0 } }),
        json!({ "party_id": e.lakshmi, "location": { "lat": 91.0, "lng": 1.0, "accuracy_m": 5.0 } }),
        json!({ "party_id": e.lakshmi, "location": { "lat": 1.0, "lng": 181.0, "accuracy_m": 5.0 } }),
        json!({ "party_id": e.lakshmi, "location": { "lat": 1.0, "lng": 1.0, "accuracy_m": -1.0 } }),
        json!({ "party_id": e.lakshmi, "location_status": "nearby" }),
        json!({ "party_id": e.lakshmi, "location_status": "denied", "checked_in_at": now_ms() + 2 * 86_400_000 }),
        json!({ "party_id": e.lakshmi, "location_status": "denied", "outcome": "sold_out" }),
    ];
    for body in bad {
        let (st, v) = b.post("/visits", &e.sp, body.clone()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{body}: {v}");
    }
    // Denied, unavailable and timeout save without coordinates.
    for s in ["denied", "unavailable", "timeout"] {
        let v = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location_status": s })).await;
        assert_eq!((v["location_status"].as_str(), v["location"].clone(), v["location_hidden"].clone()), (Some(s), Value::Null, json!(false)));
    }
    // A good reading sets the shop's location; a poor one may not.
    let good = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location": { "lat": 12.3, "lng": 76.6, "accuracy_m": 20.0 } })).await;
    let poor = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location": { "lat": 12.4, "lng": 76.7, "accuracy_m": 150.0 } })).await;
    assert_eq!((good["can"]["set_party_location"].clone(), poor["can"]["set_party_location"].clone()), (json!(true), json!(false)));
    let (st, _) = b.post(&format!("/parties/{}/location", e.lakshmi), &e.sp, json!({ "visit_id": id(&poor) })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.post(&format!("/parties/{}/location", e.ganesh), &e.sp, json!({ "visit_id": id(&good) })).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "not their party");
    let (st, _) = b.post(&format!("/parties/{}/location", e.ganesh), &b.owner, json!({ "visit_id": id(&good) })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "the visit is at another party");
    let (_, viewer) = b.member("vani", "Vani Viewer", "viewer").await;
    let (st, _) = b.post(&format!("/parties/{}/location", e.lakshmi), &viewer, json!({ "visit_id": id(&good) })).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "parties.view only");
    let (st, loc) = b.post(&format!("/parties/{}/location", e.lakshmi), &e.sp, json!({ "visit_id": id(&good) })).await;
    assert_eq!(st, StatusCode::OK, "{loc}");
    assert_eq!((loc["location"]["lat"].as_f64(), loc["location"]["lng"].as_f64()), (Some(12.3), Some(76.6)));
    assert_eq!(loc["location"]["set_by"]["name"], "Sunil Sales");
    assert_eq!(audit_detail(b, "party.location_set", &e.lakshmi)["visit_id"], id(&good).as_str());
    // Now visits get a distance: near, and about 1.1 km away (far, shown, never blocked).
    let near = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location": { "lat": 12.3005, "lng": 76.6, "accuracy_m": 10.0 } })).await;
    assert_eq!((near["distance_m"].as_f64(), near["far"].clone()), (Some(56.0), json!(false)));
    let far = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location": { "lat": 12.31, "lng": 76.6, "accuracy_m": 10.0 } })).await;
    assert_eq!(far["far"], true);
    assert!((1100.0..1125.0).contains(&far["distance_m"].as_f64().unwrap()), "{far}");
    // The party page's Visits tab, with the shop location for parties.view holders.
    let (st, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &viewer).await;
    assert_eq!(st, StatusCode::OK, "{pv}");
    assert_eq!(pv["party"]["location"]["lat"], 12.3);
    assert_eq!(pv["can_set_location"], false);
    assert_eq!(pv["visits"].as_array().unwrap().len(), 7);
    nothing_pushed(b);
}

#[tokio::test]
async fn coordinates_are_only_for_the_person_and_managers_and_salespeople_keep_to_their_own() {
    let e = env().await;
    let b = &e.b;
    let loc = json!({ "lat": 12.3, "lng": 76.6, "accuracy_m": 15.0 });
    let mine = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location": loc })).await;
    let theirs = visit(b, &b.owner, json!({ "party_id": e.ganesh, "location": loc })).await;
    // Not their party: refused.
    let (st, _) = b.post("/visits", &e.sp, json!({ "party_id": e.ganesh, "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // The salesperson sees only their own visits.
    let (_, l) = b.get("/visits", &e.sp).await;
    assert_eq!(l["visits"].as_array().unwrap().len(), 1, "{l}");
    assert_eq!(l["can_see_team"], false);
    let (st, _) = b.get(&format!("/visits/{}", id(&theirs)), &e.sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // The owner sees the team, with coordinates.
    let (_, l) = b.get("/visits", &b.owner).await;
    assert_eq!(l["visits"].as_array().unwrap().len(), 2);
    let (_, ov) = b.get(&format!("/visits/{}", id(&mine)), &b.owner).await;
    assert_eq!(ov["location"]["lat"], 12.3);
    let (_, l) = b.get(&format!("/visits?person_id={}&from={}&to={}", e.spid, today(), today()), &b.owner).await;
    assert_eq!(l["visits"].as_array().unwrap().len(), 1);
    let (_, l) = b.get(&format!("/visits?to={}", days_ago(1)), &b.owner).await;
    assert!(l["visits"].as_array().unwrap().is_empty());
    // A viewer sees team visits but not where they were.
    let (_, viewer) = b.member("vani", "Vani Viewer", "viewer").await;
    let (_, vv) = b.get(&format!("/visits/{}", id(&mine)), &viewer).await;
    assert_eq!((vv["location"].clone(), vv["location_hidden"].clone(), vv["distance_m"].clone()), (Value::Null, json!(true), Value::Null));
    assert_eq!(vv["can"], json!({ "edit": false, "cancel": false, "set_party_location": false }));
    let (st, _) = b.patch(&format!("/visits/{}", id(&mine)), &viewer, json!({ "version": 1, "note": "x" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (_, l) = b.get("/visits", &viewer).await;
    assert!(l["visits"].as_array().unwrap().iter().all(|v| v["location"].is_null()));
    // The salesperson changes their own visit today, then cancels it with a reason.
    let (st, ch) = b.patch(&format!("/visits/{}", id(&mine)), &e.sp, json!({ "version": 1, "outcome": "no_order", "checked_out_at": now_ms() })).await;
    assert_eq!(st, StatusCode::OK, "{ch}");
    assert_eq!((ch["outcome"].as_str(), ch["version"].as_i64()), (Some("no_order"), Some(2)));
    let (st, _) = b.patch(&format!("/visits/{}", id(&mine)), &e.sp, json!({ "version": 1, "note": "stale" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.patch(&format!("/visits/{}", id(&mine)), &e.sp, json!({ "version": 2, "checked_out_at": 1_600_000_000_000i64 })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "check-out before check-in");
    let (st, _) = b.post(&format!("/visits/{}/cancel", id(&mine)), &e.sp, json!({ "version": 2 })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a reason is needed");
    let (st, c) = b.post(&format!("/visits/{}/cancel", id(&mine)), &e.sp, json!({ "version": 2, "reason": "Wrong shop" })).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    assert_eq!(c["status"], "cancelled");
    let (st, _) = b.patch(&format!("/visits/{}", id(&mine)), &e.sp, json!({ "version": 3, "note": "x" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, l) = b.get("/visits?status=cancelled", &b.owner).await;
    assert_eq!(l["visits"].as_array().unwrap().len(), 1);
    // Visits are never deleted.
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM visit", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 2);
    nothing_pushed(b);
}

#[tokio::test]
async fn offline_visits_are_accepted_late_with_the_delay_audited_and_follow_ups_are_made() {
    let e = env().await;
    let b = &e.b;
    let saved = days_ago(3);
    let v = visit(b, &e.sp, json!({ "id": "offline-visit-0001", "party_id": e.lakshmi, "offline": true, "written_at": saved,
        "checked_in_at": now_ms() - 3 * 86_400_000, "location_status": "timeout",
        "outcome": "follow_up", "note": "Owner away; come back", "next_visit_on": days_ago(-2) })).await;
    assert_eq!((v["offline"].clone(), v["written_at"].as_str()), (json!(true), Some(saved.as_str())));
    let a = audit_detail(b, "visit.checked_in", "offline-visit-0001");
    assert_eq!((a["delay_days"].as_i64(), a["written_at"].as_str()), (Some(3), Some(saved.as_str())));
    assert!(a.get("lat").is_none(), "no coordinates in the audit log");
    // The follow-up for the next visit, linked to the visit.
    let fu = v["links"].as_array().unwrap().iter().find(|l| l["kind"] == "followup").expect("a follow-up link").clone();
    let (kind, next, status, assigned): (String, String, String, String) = b.h.state.0.store.read(|c| {
        c.query_row("SELECT kind, next_date, status, assigned_to FROM follow_up WHERE id = ?1", [fu["target_id"].as_str().unwrap()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
    }).unwrap();
    assert_eq!((kind.as_str(), next, status.as_str(), assigned), ("visit", days_ago(-2), "open", e.spid.clone()));
    let (_, f) = b.get(&format!("/follow-ups?party_id={}", e.lakshmi), &b.owner).await;
    assert_eq!(f["follow_ups"].as_array().unwrap().len(), 1, "{f}");
    // A bad day is refused with its own code; a resend is kept once.
    let (st, x) = b.post("/visits", &e.sp, json!({ "party_id": e.lakshmi, "offline": true, "written_at": days_ago(-5), "location_status": "denied" })).await;
    assert_eq!((st, x["error"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_written_at")));
    let again = visit(b, &e.sp, json!({ "id": "offline-visit-0001", "party_id": e.lakshmi, "offline": true, "written_at": saved, "location_status": "timeout" })).await;
    assert_eq!(again["links"].as_array().unwrap().len(), 1);
    // Yesterday's own visit: the outcome cannot be changed online today, but an offline change
    // saved on the visit's day still arrives.
    let (st, _) = b.patch("/visits/offline-visit-0001", &e.sp, json!({ "version": 1, "note": "late note" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, ch) = b.patch("/visits/offline-visit-0001", &e.sp, json!({ "version": 1, "note": "phone note", "offline": true, "written_at": saved })).await;
    assert_eq!(st, StatusCode::OK, "{ch}");
    // A follow-up made later from a changed outcome, and links to the party's own records only.
    let v2 = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied" })).await;
    let (st, ch) = b.patch(&format!("/visits/{}", id(&v2)), &e.sp, json!({ "version": 1, "outcome": "follow_up", "next_visit_on": days_ago(-7),
        "links": [{ "kind": "followup", "target_id": fu["target_id"] }] })).await;
    assert_eq!(st, StatusCode::OK, "{ch}");
    assert_eq!(ch["links"].as_array().unwrap().len(), 1, "an existing follow-up link means none is made: {ch}");
    let (st, _) = b.patch(&format!("/visits/{}", id(&v2)), &e.sp, json!({ "version": 2, "links": [{ "kind": "order", "target_id": "no-such-order" }] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = b.patch(&format!("/visits/{}", id(&v2)), &e.sp, json!({ "version": 2, "links": [{ "kind": "photo", "target_id": "x" }] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // The offline pack: today's and tomorrow's plan, the salesperson's parties only.
    let (st, pack) = b.get("/visits/offline-pack", &e.sp).await;
    assert_eq!(st, StatusCode::OK, "{pack}");
    assert_eq!(pack["plans"].as_array().unwrap().len(), 2);
    assert_eq!(pack["plans"][0]["date"], today());
    let parties = pack["companies"][0]["parties"].as_array().unwrap();
    assert_eq!(parties.len(), 1);
    assert_eq!(parties[0]["name"], "Lakshmi Stores");
    assert!(parties[0].get("lat").is_none());
    nothing_pushed(b);
}

#[tokio::test]
async fn one_plan_covers_two_companies_and_a_collection_executive_records_visits() {
    let e = env().await;
    let b = &e.b;
    let (st, w) = b.h.post("/workspaces", Some(&b.owner), json!({ "name": "Vamana Enterprises" })).await;
    assert_eq!(st, StatusCode::OK, "{w}");
    let vam = id(&w);
    let (st, shop) = b.h.post(&format!("/w/{vam}/parties"), Some(&b.owner), json!({ "name": "Vamana Hardware", "roles": ["customer"], "city": "Mandya" })).await;
    assert_eq!(st, StatusCode::OK, "{shop}");
    let d = today();
    let (st, p) = b
        .put("/visit-plans", &b.owner, json!({ "date": d, "stops": [
            { "workspace_id": b.ws, "party_id": e.lakshmi }, { "workspace_id": vam, "party_id": id(&shop) },
        ] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["stops"].as_array().unwrap().iter().map(|s| s["company"]["name"].clone()).collect::<Vec<_>>(), vec![json!("Demo Traders"), json!("Vamana Enterprises")]);
    // A visit at the Vamana stop, from Demo Traders' address: kept in Vamana.
    let v = visit(b, &b.owner, json!({ "workspace_id": vam, "party_id": id(&shop), "plan_stop_id": p["stops"][1]["id"], "location_status": "denied" })).await;
    assert_eq!(v["company"]["name"], "Vamana Enterprises");
    let ws: String = b.h.state.0.store.read(|c| c.query_row("SELECT workspace_id FROM audit_log WHERE entity_id = ?1", [id(&v)], |r| r.get(0))).unwrap();
    assert_eq!(ws, vam);
    // A stop ID of another party is not trusted: the visit is kept as unplanned.
    let v2 = visit(b, &b.owner, json!({ "party_id": e.ganesh, "plan_stop_id": p["stops"][0]["id"], "location_status": "denied" })).await;
    assert_eq!(v2["plan_stop_id"], Value::Null);
    assert_eq!(audit_detail(b, "visit.checked_in", &id(&v2))["plan_stop_dropped"], true);
    let (_, p) = b.get("/visit-plans", &b.owner).await;
    assert_eq!(p["progress"]["visited"], 1);
    // The salesperson is not in Vamana: not found.
    let (st, _) = b.post("/visits", &e.sp, json!({ "workspace_id": vam, "party_id": id(&shop), "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // A collection executive records a visit at their party and may edit it any day (routes.edit Own).
    let (ceid, ce) = b.member("kiran", "Kiran Collects", "collection_executive").await;
    let (st, v) = b.patch(&format!("/parties/{}", e.ganesh), &b.owner, json!({ "collector_id": ceid })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let cv = visit(b, &ce, json!({ "party_id": e.ganesh, "location_status": "denied", "outcome": "payment_collected", "checked_in_at": now_ms() - 2 * 86_400_000 })).await;
    assert_eq!(cv["can"]["edit"], true);
    let (st, _) = b.patch(&format!("/visits/{}", id(&cv)), &ce, json!({ "version": 1, "note": "Cheque 1234" })).await;
    assert_eq!(st, StatusCode::OK);
    // But not the owner's visit at the same party.
    let (st, _) = b.get(&format!("/visits/{}", id(&v2)), &ce).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    nothing_pushed(b);
}

#[tokio::test]
async fn the_visit_list_defaults_to_the_last_30_days_and_last_visit_shows_anyones_latest_visit() {
    let e = env().await;
    let b = &e.b;
    // The owner visited Lakshmi 40 days ago and today; the salesperson cannot see those visits.
    let old = visit(b, &b.owner, json!({ "party_id": e.lakshmi, "location_status": "denied", "checked_in_at": now_ms() - 40 * 86_400_000 })).await;
    let recent = visit(b, &b.owner, json!({ "party_id": e.lakshmi, "location": { "lat": 12.3, "lng": 76.6, "accuracy_m": 9.0 },
        "outcome": "order_taken", "note": "Private note" })).await;
    let (_, l) = b.get("/visits", &b.owner).await;
    assert_eq!(l["visits"].as_array().unwrap().iter().map(|v| v["id"].clone()).collect::<Vec<_>>(), vec![recent["id"].clone()], "{l}");
    assert_eq!((l["from"].as_str(), l["to"].clone()), (Some(days_ago(29).as_str()), Value::Null));
    let (_, l) = b.get(&format!("/visits?from={}", days_ago(60)), &b.owner).await;
    assert_eq!(l["visits"].as_array().unwrap().len(), 2);
    let (_, l) = b.get(&format!("/visits?to={}", days_ago(35)), &b.owner).await;
    assert_eq!(l["visits"].as_array().unwrap().iter().map(|v| v["id"].clone()).collect::<Vec<_>>(), vec![old["id"].clone()], "only `to`: no default start");

    // On the salesperson's plan: the latest visit by anyone, without coordinates or the note.
    let (st, p) = b.put("/visit-plans", &e.sp, json!({ "date": today(), "stops": [{ "workspace_id": b.ws, "party_id": e.lakshmi }] })).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    let last = p["stops"][0]["last_visit"].clone();
    assert_eq!(last["at"], recent["checked_in_at"]);
    assert_eq!((last["date"].as_str(), last["outcome"].as_str()), (Some(today().as_str()), Some("order_taken")));
    assert_eq!(last["person"]["name"], "Asha Owner");
    let mut keys: Vec<&str> = last.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, vec!["at", "date", "outcome", "person"]);
    let (st, _) = b.get(&format!("/visits/{}", id(&recent)), &e.sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "the visit itself stays hidden");
    // The party page too; a cancelled visit does not count.
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &e.sp).await;
    assert_eq!(pv["last_visit"]["at"], recent["checked_in_at"]);
    assert!(pv["visits"].as_array().unwrap().is_empty());
    let (st, _) = b.post(&format!("/visits/{}/cancel", id(&recent)), &b.owner, json!({ "version": 1, "reason": "Entered twice" })).await;
    assert_eq!(st, StatusCode::OK);
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &e.sp).await;
    assert_eq!(pv["last_visit"]["at"], old["checked_in_at"]);
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.ganesh), &b.owner).await;
    assert_eq!(pv["last_visit"], Value::Null);
    nothing_pushed(b);
}
