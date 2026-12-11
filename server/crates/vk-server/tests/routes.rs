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
    let (st, v) = b.post("/routes", &b.owner, json!({ "name": "monday north" })).await;
    assert_eq!((st, v["message"].as_str()), (StatusCode::CONFLICT, Some("monday north is already a beat here")));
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
    let (st, _) = b.post(&format!("/routes/{}/archive", id(&r)), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "archiving needs the version");
    let (st, x) = b.post(&format!("/routes/{}/archive", id(&r)), &b.owner, json!({ "version": r2["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{x}");
    assert_eq!(x["archived"], true);
    let (st, _) = b.post(&format!("/routes/{}/archive", id(&r)), &b.owner, json!({ "version": x["version"] })).await;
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
    assert_eq!(v["message"], "Ganesh Agencies is not one of Sunil Sales's parties in Demo Traders");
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
    assert_eq!(l["loaded"], json!({ "added": 0, "already_planned": 1, "not_in_scope": 1, "not_in_scope_names": [], "archived": 0 }), "the salesperson may not see Ganesh");
    // The owner loading it into the salesperson's plan sees which party was left out.
    let (st, lo) = b.post("/visit-plans/load-route", &b.owner, json!({ "date": d, "person_id": e.spid, "route_id": id(&r) })).await;
    assert_eq!(st, StatusCode::OK, "{lo}");
    assert_eq!(lo["loaded"]["not_in_scope_names"], json!(["Ganesh Agencies"]));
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
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &b.owner).await;
    let pver = pv["party"]["version"].clone();
    let (st, _) = b.post(&format!("/parties/{}/location", e.lakshmi), &e.sp, json!({ "visit_id": id(&poor), "version": pver })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.post(&format!("/parties/{}/location", e.lakshmi), &e.sp, json!({ "visit_id": id(&good) })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "the party's version is required");
    let (st, _) = b.post(&format!("/parties/{}/location", e.lakshmi), &e.sp, json!({ "visit_id": id(&good), "version": 999 })).await;
    assert_eq!(st, StatusCode::CONFLICT, "a stale party version");
    let (st, _) = b.post(&format!("/parties/{}/location", e.ganesh), &e.sp, json!({ "visit_id": id(&good) })).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "not their party");
    let (st, _) = b.post(&format!("/parties/{}/location", e.ganesh), &b.owner, json!({ "visit_id": id(&good) })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "the visit is at another party");
    let (_, viewer) = b.member("vani", "Vani Viewer", "viewer").await;
    let (st, _) = b.post(&format!("/parties/{}/location", e.lakshmi), &viewer, json!({ "visit_id": id(&good), "version": pver })).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "parties.view only");
    let (st, loc) = b.post(&format!("/parties/{}/location", e.lakshmi), &e.sp, json!({ "visit_id": id(&good), "version": pver })).await;
    assert_eq!(st, StatusCode::OK, "{loc}");
    assert_eq!((loc["location"]["lat"].as_f64(), loc["location"]["lng"].as_f64()), (Some(12.3), Some(76.6)));
    assert_eq!(loc["location"]["set_by"]["name"], "Sunil Sales");
    let a = audit_detail(b, "party.location_set", &e.lakshmi);
    assert!(a.get("visit_id").is_none(), "{a}");
    assert_eq!(a["new"], json!({ "lat": 12.3, "lng": 76.6 }));
    // Replacing it: managers only. A later good visit by the salesperson cannot move the shop.
    let again = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location": { "lat": 12.3001, "lng": 76.6, "accuracy_m": 5.0 } })).await;
    assert_eq!(again["can"]["set_party_location"], false);
    let (st, _) = b.post(&format!("/parties/{}/location", e.lakshmi), &e.sp, json!({ "visit_id": id(&again), "version": loc["version"] })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (_, ov) = b.get(&format!("/visits/{}", id(&again)), &b.owner).await;
    assert_eq!(ov["can"]["set_party_location"], true, "the owner is a manager");
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &b.owner).await;
    assert_eq!(pv["party"]["version"], loc["version"]);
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
    assert_eq!(pv["visits"].as_array().unwrap().len(), 8);
    assert_eq!(pv["can_see_visits"], true);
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
    assert_eq!((vv["checked_in_at"].clone(), vv["created_at"].clone(), vv["times_hidden"].clone()), (Value::Null, Value::Null, json!(true)));
    assert_eq!(vv["visit_date"], today());
    assert!(vv["history"].as_array().unwrap().iter().all(|h| h["at"].is_null() && h["date"] == today().as_str()));
    // The person and managers get the times.
    assert!(mine["checked_in_at"].is_i64() && ov["checked_in_at"].is_i64());
    assert_eq!(mine["recorded_late"], false);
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
    assert_eq!(ch["links"].as_array().unwrap().len(), 2, "the linked follow-up and the visit's own new one: {ch}");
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
    // The plan's audit entry (in Demo Traders, where it was saved) names only Demo Traders' stop.
    let a = audit_detail(b, "visit_plan.saved", &id(&p));
    assert_eq!(a["new_stops"], json!([{ "party_id": e.lakshmi, "status": "planned" }]));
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
    assert_eq!(last["at"], Value::Null, "the salesperson cannot see the owner's visit, so no time");
    assert_eq!((last["date"].as_str(), last["outcome"].as_str()), (Some(today().as_str()), Some("order_taken")));
    assert_eq!(last["person"]["name"], "Asha Owner");
    let mut keys: Vec<&str> = last.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, vec!["at", "date", "outcome", "person"]);
    let (st, _) = b.get(&format!("/visits/{}", id(&recent)), &e.sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "the visit itself stays hidden");
    // The party page too; a cancelled visit does not count.
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &e.sp).await;
    assert_eq!((pv["last_visit"]["at"].clone(), pv["last_visit"]["outcome"].as_str()), (Value::Null, Some("order_taken")));
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &b.owner).await;
    assert_eq!(pv["last_visit"]["at"], recent["checked_in_at"], "the owner sees that visit, so the time too");
    // An accountant (parties.view, no routes.view) sees the party and nothing about visits.
    let (_, acct) = b.member("ravi", "Ravi Accountant", "accountant").await;
    let (st, pa) = b.get(&format!("/parties/{}/visits", e.lakshmi), &acct).await;
    assert_eq!(st, StatusCode::OK, "{pa}");
    assert_eq!((pa["last_visit"].clone(), pa["visits"].clone(), pa["can_see_visits"].clone()), (Value::Null, json!([]), json!(false)));
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &e.sp).await;
    assert!(pv["visits"].as_array().unwrap().is_empty());
    let (st, _) = b.post(&format!("/visits/{}/cancel", id(&recent)), &b.owner, json!({ "version": 1, "reason": "Entered twice" })).await;
    assert_eq!(st, StatusCode::OK);
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.lakshmi), &b.owner).await;
    assert_eq!(pv["last_visit"]["at"], old["checked_in_at"]);
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.ganesh), &b.owner).await;
    assert_eq!(pv["last_visit"], Value::Null);
    nothing_pushed(b);
}

// ---------- the review fixes ----------

fn sql(b: &Books, q: &str, args: &[&str]) {
    b.h.state.0.store.write(|tx| tx.execute(q, rusqlite::params_from_iter(args.iter())).map(|_| ()).map_err(vk_store::Error::from)).unwrap();
}

fn one(b: &Books, q: &str, arg: &str) -> Value {
    b.h.state
        .0
        .store
        .read(|c| {
            c.query_row(q, [arg], |r| {
                Ok(match r.get_ref(0)? {
                    rusqlite::types::ValueRef::Null => Value::Null,
                    rusqlite::types::ValueRef::Integer(i) => json!(i),
                    rusqlite::types::ValueRef::Real(f) => json!(f),
                    rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                    rusqlite::types::ValueRef::Blob(_) => Value::Null,
                })
            })
        })
        .unwrap()
}

/// A member limited to a new Hassan branch, on the Warehouse Staff role changed to routes view,
/// assign and edit plus sales.create at Branch scope (no parties.view). Ganesh is in Hassan.
async fn branch_member(e: &Env) -> (String, String) {
    let b = &e.b;
    let (uid, token) = b.member("bina", "Bina Branch", "warehouse_staff").await;
    let (st, br) = b.post("/branches", &b.owner, json!({ "code": "HSN", "name": "Hassan" })).await;
    assert_eq!(st, StatusCode::OK, "{br}");
    let (_, members) = b.get("/members", &b.owner).await;
    let m = members["members"].as_array().unwrap().iter().find(|m| m["display_name"] == "Bina Branch").unwrap().clone();
    let (st, v) = b.patch(&format!("/members/{}", m["member_id"].as_str().unwrap()), &b.owner, json!({ "branch_ids": [br["id"]], "version": m["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, roles) = b.get("/roles", &b.owner).await;
    let role = roles["roles"].as_array().unwrap().iter().find(|r| r["code"] == "warehouse_staff").unwrap().clone();
    let perms: Vec<Value> = [("routes", "view"), ("routes", "assign"), ("routes", "edit"), ("sales", "create")]
        .iter()
        .map(|(m, a)| json!({ "module": m, "action": a, "scope": "branch" }))
        .collect();
    let (st, v) = b.put(&format!("/roles/{}/permissions", role["id"].as_str().unwrap()), &b.owner, json!({ "version": role["version"], "permissions": perms })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    sql(b, "UPDATE party SET branch_id = ?1 WHERE id = ?2", &[br["id"].as_str().unwrap(), &e.ganesh]);
    (uid, token)
}

#[tokio::test]
async fn branch_scope_hidden_stops_and_details_and_viewers_cannot_record() {
    let e = env().await;
    let b = &e.b;
    let (_, bina) = branch_member(&e).await;
    // A follow-up of Ganesh, linked to the owner's visit there.
    let (st, f) = b.post("/follow-ups", &b.owner, json!({ "party_id": e.ganesh, "kind": "note", "note": "Ask about the cheque", "next_date": days_ago(-3) })).await;
    assert_eq!(st, StatusCode::OK, "{f}");
    let at_ganesh = visit(b, &b.owner, json!({ "party_id": e.ganesh, "location": { "lat": 12.3, "lng": 76.6, "accuracy_m": 8.0 },
        "links": [{ "kind": "followup", "target_id": id(&f) }] })).await;
    assert_eq!(at_ganesh["links"].as_array().unwrap().len(), 1);
    let at_lakshmi = visit(b, &b.owner, json!({ "party_id": e.lakshmi, "location_status": "denied" })).await;
    // Bina sees the Hassan party's visit (no coordinates, no times, no follow-up link without
    // parties.view), not Lakshmi's.
    let (_, l) = b.get("/visits", &bina).await;
    let rows = l["visits"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{l}");
    assert_eq!(rows[0]["id"], at_ganesh["id"]);
    assert_eq!((rows[0]["location"].clone(), rows[0]["checked_in_at"].clone(), rows[0]["links"].clone()), (Value::Null, Value::Null, json!([])));
    assert_eq!(l["can_see_team"], true);
    let (st, _) = b.get(&format!("/visits/{}", id(&at_lakshmi)), &bina).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // Bina records at Ganesh, not at Lakshmi; she edits Ganesh visits with routes.edit Branch.
    visit(b, &bina, json!({ "party_id": e.ganesh, "location_status": "denied" })).await;
    let (st, _) = b.post("/visits", &bina, json!({ "party_id": e.lakshmi, "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, v) = b.patch(&format!("/visits/{}", id(&at_ganesh)), &bina, json!({ "version": 1, "note": "Seen by the branch" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // Route: Bina sees only Ganesh; replacing the stops keeps Lakshmi.
    let (_, r) = b.post("/routes", &b.owner, json!({ "name": "Hassan loop", "stops": [e.lakshmi, e.ganesh] })).await;
    let (_, rb) = b.get(&format!("/routes/{}", id(&r)), &bina).await;
    assert_eq!((rb["stops"].as_array().unwrap().len(), rb["hidden_stops"].as_i64()), (1, Some(1)));
    assert_eq!(rb["can"]["edit"], true);
    let (st, v) = b.patch(&format!("/routes/{}", id(&r)), &bina, json!({ "version": r["version"], "stops": [e.ganesh] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, ro) = b.get(&format!("/routes/{}", id(&r)), &b.owner).await;
    assert_eq!(ro["stops"].as_array().unwrap().iter().map(|s| s["party_id"].clone()).collect::<Vec<_>>(), vec![json!(e.ganesh), json!(e.lakshmi)]);

    // Plan: the salesperson collects at Ganesh too. Bina plans their day: Lakshmi stays, hidden.
    let (st, _) = b.patch(&format!("/parties/{}", e.ganesh), &b.owner, json!({ "collector_id": e.spid })).await;
    assert_eq!(st, StatusCode::OK);
    let d = today();
    let (_, p) = b.put("/visit-plans", &b.owner, json!({ "date": d, "person_id": e.spid, "stops": [{ "workspace_id": b.ws, "party_id": e.lakshmi }] })).await;
    let (st, pb) = b.get(&format!("/visit-plans?person_id={}", e.spid), &bina).await;
    assert_eq!(st, StatusCode::OK, "{pb}");
    assert_eq!((pb["stops"].as_array().unwrap().len(), pb["hidden_stops"].as_i64()), (0, Some(1)));
    let (st, pb) = b.put("/visit-plans", &bina, json!({ "date": d, "person_id": e.spid, "version": p["version"], "stops": [{ "workspace_id": b.ws, "party_id": e.ganesh }] })).await;
    assert_eq!(st, StatusCode::OK, "{pb}");
    let (_, po) = b.get(&format!("/visit-plans?person_id={}", e.spid), &b.owner).await;
    assert_eq!(po["stops"].as_array().unwrap().iter().map(|s| s["party"]["name"].clone()).collect::<Vec<_>>(), vec![json!("Ganesh Agencies"), json!("Lakshmi Stores")]);
    // Plans for someone outside the organisation are not found.
    let (st, _) = b.get("/visit-plans?person_id=no-such-person", &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // A Viewer looks but never records: no visits, no plan stops.
    let (_, viewer) = b.member("vani", "Vani Viewer", "viewer").await;
    let (st, _) = b.post("/visits", &viewer, json!({ "party_id": e.ganesh, "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.put("/visit-plans", &viewer, json!({ "date": d, "stops": [{ "workspace_id": b.ws, "party_id": e.lakshmi }] })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (_, vp) = b.get("/visit-plans", &viewer).await;
    assert_eq!(vp["can"]["edit"], false);
    nothing_pushed(b);
}

#[tokio::test]
async fn party_location_rules_far_needs_a_good_reading_and_the_audit_keeps_only_far() {
    let e = env().await;
    let b = &e.b;
    let ver = |v: &Value| v["party"]["version"].clone();
    let (_, pv) = b.get(&format!("/parties/{}/visits", e.ganesh), &b.owner).await;
    // A good reading from more than 7 days ago is refused.
    let old = visit(b, &b.owner, json!({ "party_id": e.ganesh, "checked_in_at": now_ms() - 8 * 86_400_000,
        "location": { "lat": 12.3, "lng": 76.6, "accuracy_m": 10.0 } })).await;
    assert_eq!(old["can"]["set_party_location"], false);
    assert_eq!(old["recorded_late"], true);
    let (st, _) = b.post(&format!("/parties/{}/location", e.ganesh), &b.owner, json!({ "visit_id": id(&old), "version": ver(&pv) })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let fresh = visit(b, &b.owner, json!({ "party_id": e.ganesh, "location": { "lat": 12.3, "lng": 76.6, "accuracy_m": 10.0 } })).await;
    let (st, loc) = b.post(&format!("/parties/{}/location", e.ganesh), &b.owner, json!({ "visit_id": id(&fresh), "version": ver(&pv) })).await;
    assert_eq!(st, StatusCode::OK, "{loc}");
    // Denied: no distance, no flag. A poor reading far away: the distance (for the person), but
    // no flag either way.
    let denied = visit(b, &b.owner, json!({ "party_id": e.ganesh, "location_status": "denied" })).await;
    assert_eq!((denied["distance_m"].clone(), denied["far"].clone()), (Value::Null, Value::Null));
    let poor = visit(b, &b.owner, json!({ "party_id": e.ganesh, "location": { "lat": 12.32, "lng": 76.6, "accuracy_m": 400.0 } })).await;
    assert_eq!(poor["far"], Value::Null);
    assert!(poor["distance_m"].as_f64().unwrap() > 2000.0);
    let good_far = visit(b, &b.owner, json!({ "party_id": e.ganesh, "location": { "lat": 12.32, "lng": 76.6, "accuracy_m": 30.0 } })).await;
    assert_eq!(good_far["far"], true);
    let a = audit_detail(b, "visit.checked_in", &id(&good_far));
    assert_eq!(a["far"], true);
    assert!(a.get("distance_m").is_none() && a.get("accuracy_m").is_none() && a.get("lat").is_none(), "{a}");
    assert_eq!(audit_detail(b, "visit.checked_in", &id(&poor))["far"], Value::Null);
    nothing_pushed(b);
}

#[tokio::test]
async fn late_check_ins_offline_edit_windows_and_managers_changing_others_visits() {
    let e = env().await;
    let b = &e.b;
    // Online, but checked in 7 hours ago: recorded late, the delay audited, seen by everyone.
    let late = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied", "checked_in_at": now_ms() - 7 * 3_600_000 })).await;
    assert_eq!(late["recorded_late"], true);
    assert!(audit_detail(b, "visit.checked_in", &id(&late))["delay_days"].is_i64());
    let (_, viewer) = b.member("vani", "Vani Viewer", "viewer").await;
    let (_, vv) = b.get(&format!("/visits/{}", id(&late)), &viewer).await;
    assert_eq!((vv["recorded_late"].clone(), vv["checked_in_at"].clone()), (json!(true), Value::Null));
    let now = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied" })).await;
    assert_eq!(now["recorded_late"], false);
    assert_eq!(audit_detail(b, "visit.checked_in", &id(&now))["delay_days"], Value::Null);

    // Yesterday's visit: the salesperson cannot cancel it online today; the owner (a manager) can.
    let y = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied", "checked_in_at": now_ms() - 86_400_000 })).await;
    assert_eq!(y["can"]["cancel"], false);
    let (st, _) = b.post(&format!("/visits/{}/cancel", id(&y)), &e.sp, json!({ "version": 1, "reason": "Wrong day" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, c) = b.post(&format!("/visits/{}/cancel", id(&y)), &b.owner, json!({ "version": 1, "reason": "Wrong day" })).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    assert_eq!(c["cancelled_by"]["name"], "Asha Owner");

    // An offline change counts on the phone's day only within 3 days of the visit.
    let five = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied", "offline": true, "written_at": days_ago(5),
        "checked_in_at": now_ms() - 5 * 86_400_000 })).await;
    let (st, _) = b.patch(&format!("/visits/{}", id(&five)), &e.sp, json!({ "version": 1, "note": "late", "offline": true, "written_at": days_ago(1) })).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "4 days after the visit");
    let (st, v) = b.patch(&format!("/visits/{}", id(&five)), &e.sp, json!({ "version": 1, "note": "on time", "offline": true, "written_at": days_ago(5) })).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // The owner records "follow up" on the salesperson's visit: the follow-up is the
    // salesperson's. Cancelling the visit closes it.
    let (st, ch) = b.patch(&format!("/visits/{}", id(&now)), &b.owner, json!({ "version": 1, "outcome": "follow_up", "next_visit_on": days_ago(-4) })).await;
    assert_eq!(st, StatusCode::OK, "{ch}");
    let fid = ch["links"].as_array().unwrap().iter().find(|l| l["kind"] == "followup").unwrap()["target_id"].as_str().unwrap().to_string();
    assert_eq!(one(b, "SELECT assigned_to FROM follow_up WHERE id = ?1", &fid), json!(e.spid));
    let (_, me) = b.h.get("/me", &b.owner).await;
    assert_eq!(one(b, "SELECT created_by FROM follow_up WHERE id = ?1", &fid), me["user"]["id"]);
    let (st, c) = b.post(&format!("/visits/{}/cancel", id(&now)), &b.owner, json!({ "version": ch["version"], "reason": "Duplicate" })).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    assert_eq!(one(b, "SELECT status FROM follow_up WHERE id = ?1", &fid), json!("cancelled"));
    assert_eq!(audit_detail(b, "follow_up.closed", &fid)["visit_id"], id(&now).as_str());
    nothing_pushed(b);
}

#[tokio::test]
async fn plan_stops_link_only_on_their_day_archived_parties_and_load_route_edges() {
    let e = env().await;
    let b = &e.b;
    let tomorrow = days_ago(-1);
    let (_, pt) = b.put("/visit-plans", &e.sp, json!({ "date": tomorrow, "stops": [{ "workspace_id": b.ws, "party_id": e.lakshmi }] })).await;
    let v = visit(b, &e.sp, json!({ "party_id": e.lakshmi, "plan_stop_id": pt["stops"][0]["id"], "location_status": "denied" })).await;
    assert_eq!(v["plan_stop_id"], Value::Null, "tomorrow's stop is not today's visit");
    // Visiting a skipped stop puts it back to planned (and it shows visited).
    let (_, p) = b.put("/visit-plans", &e.sp, json!({ "date": today(), "stops": [{ "workspace_id": b.ws, "party_id": e.lakshmi }] })).await;
    let stop = id(&p["stops"][0]);
    let (st, _) = b.post(&format!("/visit-plans/stops/{stop}/skip"), &e.sp, json!({ "reason": "Rain" })).await;
    assert_eq!(st, StatusCode::OK);
    visit(b, &e.sp, json!({ "party_id": e.lakshmi, "plan_stop_id": stop, "location_status": "denied" })).await;
    assert_eq!(one(b, "SELECT status FROM visit_plan_stop WHERE id = ?1", &stop), json!("planned"));
    let (_, p) = b.get("/visit-plans", &e.sp).await;
    assert_eq!(p["stops"][0]["status"], "visited");

    // Load a route: a stale version and an archived route are refused; an archived party is counted.
    let (_, r) = b.post("/routes", &b.owner, json!({ "name": "Both", "stops": [e.lakshmi, e.ganesh] })).await;
    let (_, mine) = b.put("/visit-plans", &b.owner, json!({ "date": tomorrow, "stops": [] })).await;
    let (st, _) = b.post("/visit-plans/load-route", &b.owner, json!({ "date": tomorrow, "route_id": id(&r), "version": 99 })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let kept = visit(b, &b.owner, json!({ "id": "owner-ganesh-0001", "party_id": e.ganesh, "location_status": "denied" })).await;
    sql(b, "UPDATE party SET archived_at = 1 WHERE id = ?1", &[&e.ganesh]);
    let (st, l) = b.post("/visit-plans/load-route", &b.owner, json!({ "date": tomorrow, "route_id": id(&r), "version": mine["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!(l["loaded"], json!({ "added": 1, "already_planned": 0, "not_in_scope": 0, "not_in_scope_names": [], "archived": 1 }));
    // Archived: not added to a plan, no new visit; a resend of a stored visit is still answered.
    let (st, x) = b.put("/visit-plans", &b.owner, json!({ "date": tomorrow, "version": l["version"], "stops": [
        { "workspace_id": b.ws, "party_id": e.lakshmi }, { "workspace_id": b.ws, "party_id": e.ganesh }] })).await;
    assert_eq!((st, x["error"].as_str()), (StatusCode::CONFLICT, Some("party_archived")), "{x}");
    let (st, x) = b.post("/visits", &b.owner, json!({ "party_id": e.ganesh, "location_status": "denied" })).await;
    assert_eq!((st, x["error"].as_str()), (StatusCode::CONFLICT, Some("party_archived")));
    let again = visit(b, &b.owner, json!({ "id": "owner-ganesh-0001", "party_id": e.ganesh, "location_status": "denied" })).await;
    assert_eq!(again["id"], kept["id"]);
    let (_, ar) = b.get(&format!("/routes/{}", id(&r)), &b.owner).await;
    let (st, _) = b.post(&format!("/routes/{}/archive", id(&r)), &b.owner, json!({ "version": ar["version"] })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b.post("/visit-plans/load-route", &b.owner, json!({ "date": tomorrow, "route_id": id(&r) })).await;
    assert_eq!(st, StatusCode::CONFLICT, "archived route");
    nothing_pushed(b);
}

#[tokio::test]
async fn links_need_a_live_record_the_person_may_see_and_the_offline_pack_holds_the_day() {
    let e = env().await;
    let b = &e.b;
    let (st, f) = b.post("/follow-ups", &e.sp, json!({ "party_id": e.lakshmi, "kind": "note", "note": "Call back", "next_date": days_ago(-2) })).await;
    assert_eq!(st, StatusCode::OK, "{f}");
    let (st, _) = b.post(&format!("/follow-ups/{}/close", id(&f)), &e.sp, json!({ "status": "cancelled" })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b.post("/visits", &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied", "links": [{ "kind": "followup", "target_id": id(&f) }] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a cancelled follow-up");
    // A collection executive has no sales.view: no order links.
    let (ceid, ce) = b.member("kiran", "Kiran Collects", "collection_executive").await;
    b.patch(&format!("/parties/{}", e.ganesh), &b.owner, json!({ "collector_id": ceid })).await;
    let (st, _) = b.post("/visits", &ce, json!({ "party_id": e.ganesh, "location_status": "denied", "links": [{ "kind": "order", "target_id": "some-order-id" }] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // The offline pack: today's plan, the salesperson's routes and parties, no coordinates.
    let (_, r) = b.post("/routes", &b.owner, json!({ "name": "Friday", "assigned_to": e.spid, "stops": [e.ganesh, e.lakshmi] })).await;
    let (_, _) = b.put("/visit-plans", &e.sp, json!({ "date": today(), "stops": [{ "workspace_id": b.ws, "party_id": e.lakshmi }] })).await;
    let (st, pack) = b.get("/visits/offline-pack", &e.sp).await;
    assert_eq!(st, StatusCode::OK, "{pack}");
    assert_eq!((pack["today"].as_str(), pack["tomorrow"].as_str()), (Some(today().as_str()), Some(days_ago(-1).as_str())));
    assert_eq!(pack["plans"][0]["stops"].as_array().unwrap().len(), 1);
    assert_eq!(pack["plans"][1]["stops"], json!([]));
    assert_eq!(pack["routes"], json!([{ "id": id(&r), "workspace_id": b.ws, "name": "Friday", "days": [], "party_ids": [e.lakshmi] }]));
    assert_eq!(pack["companies"][0]["can_record"], true);
    assert_eq!(pack["companies"][0]["parties"].as_array().unwrap().iter().map(|p| p["name"].clone()).collect::<Vec<_>>(), vec![json!("Lakshmi Stores")]);
    assert!(!pack.to_string().contains("\"lat\""), "no coordinates in the pack");
    assert_eq!(pack["far_m"], 300.0);
    let (_, viewer) = b.member("vani", "Vani Viewer", "viewer").await;
    let (_, vpack) = b.get("/visits/offline-pack", &viewer).await;
    assert_eq!(vpack["companies"][0]["can_record"], false);
    nothing_pushed(b);
}
