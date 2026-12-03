//! Phase 4a: products made from Tally stock items, stock by godown and batch with expiry,
//! products made only in Vahikosha, photos, and who may see cost or change products.

mod common;

use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use common::books_env::{Books, today};
use common::fake_tally::Batch;
use serde_json::{Value, json};

fn in_days(n: i64) -> String {
    vk_server::api::books::add_days(&today(), n).unwrap()
}

/// A stock group, two godowns and two items: Bolt M8 (10 in stock, split 6 + 4, the 4 in a
/// batch that expires in 30 days) and Nut M8 (none in stock).
async fn with_stock() -> Books {
    let b = Books::new().await;
    let expiry = vk_tally::value::tally_date(&in_days(30));
    b.tally.with(|m| {
        m.add_master("STOCKGROUP", "Fasteners", "&#4; Primary");
        m.add_master("GODOWN", "Main Location", "&#4; Primary");
        m.add_master("GODOWN", "Mysuru Store", "&#4; Primary");
        let bolt = m.add_master("STOCKITEM", "Bolt M8", "Fasteners");
        bolt.closing = "1200.00".into();
        bolt.qty = Some(" 10 Nos".into());
        let nut = m.add_master("STOCKITEM", "Nut M8", "Fasteners");
        nut.closing = "0.00".into();
        nut.qty = Some(" 0 Nos".into());
        m.batches = vec![
            Batch {
                item: "Bolt M8".into(),
                godown: "Main Location".into(),
                batch: "Primary Batch".into(),
                qty: "6 Nos".into(),
                value: "720.00".into(),
                expiry: None,
            },
            Batch {
                item: "Bolt M8".into(),
                godown: "Mysuru Store".into(),
                batch: "B-24".into(),
                qty: "4 Nos".into(),
                value: "480.00".into(),
                expiry: Some(expiry.clone()),
            },
        ];
    });
    let run = b.sync().await;
    assert_eq!(run["status"], "ok", "{run}");
    b
}

async fn product(b: &Books, name: &str, token: &str) -> Value {
    let (st, v) = b
        .get(&format!("/products?q={}", name.replace(' ', "%20")), token)
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let id = v["products"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("no product {name}: {v}"))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, p) = b.get(&format!("/products/{id}"), token).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    p
}

#[tokio::test]
async fn products_follow_tally_with_godown_stock_and_expiry() {
    let b = with_stock().await;
    let (st, list) = b.get("/products", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 2, "{list}");
    assert_eq!(list["summary"]["stock_value_paise"], 120_000);

    let bolt = product(&b, "Bolt M8", &b.owner).await;
    assert_eq!(bolt["source"], "tally");
    assert_eq!(bolt["tally"]["linked"], true);
    assert_eq!(bolt["tally"]["group"], "Fasteners");
    assert_eq!(bolt["unit"], "Nos");
    assert_eq!(bolt["stock"]["qty"], 10_000);
    assert_eq!(bolt["stock"]["state"], "ok");
    assert_eq!(bolt["stock"]["value_paise"], 120_000);
    assert_eq!(bolt["stock"]["avg_cost_paise"], 12_000, "120 per Nos");
    let godowns = bolt["godowns"].as_array().unwrap();
    assert_eq!(godowns.len(), 2, "{bolt}");
    assert_eq!(godowns[0]["godown"], "Main Location");
    assert_eq!(godowns[0]["qty"], 6_000);
    assert_eq!(godowns[1]["qty"], 4_000);
    assert_eq!(bolt["godown_check"]["adds_up"], true, "{bolt}");
    let batches = bolt["batches"].as_array().unwrap();
    assert_eq!(
        batches.len(),
        1,
        "only the real batch, not Tally's Primary Batch: {bolt}"
    );
    assert_eq!(batches[0]["batch"], "B-24");
    assert_eq!(batches[0]["expiry"], in_days(30));
    assert_eq!(batches[0]["days_left"], 30);

    let nut = product(&b, "Nut M8", &b.owner).await;
    assert_eq!(nut["stock"]["state"], "out");

    // Near expiry, and the catalogue header counts it.
    let (_, alerts) = b.get("/stock/alerts", &b.owner).await;
    let exp = alerts["expiry"].as_array().unwrap();
    assert_eq!(exp.len(), 1, "{alerts}");
    assert_eq!(exp[0]["item"], "Bolt M8");
    assert_eq!(exp[0]["product_id"], bolt["id"]);
    assert_eq!(list["summary"]["near_expiry"], 1);

    // A minimum level makes it "low stock".
    let (st, v) = b
        .patch(
            &format!("/products/{}", bolt["id"].as_str().unwrap()),
            &b.owner,
            json!({ "min_stock_qty": 20_000 }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["stock"]["state"], "low");
    let (_, alerts) = b.get("/stock/alerts", &b.owner).await;
    assert_eq!(alerts["low"][0]["name"], "Bolt M8", "{alerts}");
    let (_, low) = b.get("/products?stock=low", &b.owner).await;
    assert_eq!(low["total"], 1);

    // The name follows Tally, and the product keeps what Vahikosha added.
    b.tally.with(|m| m.rename("Bolt M8", "Bolt M8 Zinc"));
    b.tally.with(|m| {
        for x in m.batches.iter_mut() {
            x.item = "Bolt M8 Zinc".into();
        }
    });
    b.sync().await;
    let renamed = product(&b, "Bolt M8 Zinc", &b.owner).await;
    assert_eq!(renamed["id"], bolt["id"]);
    assert_eq!(renamed["min_stock_qty"], 20_000);
    assert_eq!(renamed["godowns"].as_array().unwrap().len(), 2, "{renamed}");
}

#[tokio::test]
async fn godown_figures_that_do_not_add_up_or_fail_are_flagged_not_hidden() {
    let b = with_stock().await;
    // Tally's godown figures miss 1 Nos: the total stays, and the screen is told.
    b.tally.with(|m| {
        m.batches[0].qty = "5 Nos".into();
        m.bump();
        let a = m.alter;
        m.master("Bolt M8").alter_id = a;
    });
    b.sync().await;
    let bolt = product(&b, "Bolt M8", &b.owner).await;
    assert_eq!(bolt["stock"]["qty"], 10_000);
    assert_eq!(bolt["godown_check"]["adds_up"], false, "{bolt}");
    assert_eq!(bolt["godown_check"]["godown_total"], 9_000);

    // Tally refuses the godown request: the sync still succeeds, the last figures stay, and the
    // error is kept to show.
    b.tally.with(|m| {
        m.batch_error = true;
        m.bump();
        let a = m.alter;
        m.master("Nut M8").alter_id = a;
    });
    let run = b.sync().await;
    assert_eq!(run["status"], "ok", "{run}");
    let bolt = product(&b, "Bolt M8", &b.owner).await;
    assert_eq!(bolt["godowns"].as_array().unwrap().len(), 2);
    assert!(
        bolt["godown_check"]["error"]
            .as_str()
            .unwrap()
            .contains("Batch : Godown"),
        "{bolt}"
    );

    // Once Tally answers again, the error clears and removed batches go.
    b.tally.with(|m| {
        m.batch_error = false;
        m.batches.truncate(1);
        m.batches[0].qty = "10 Nos".into();
        m.bump();
        let a = m.alter;
        m.master("Nut M8").alter_id = a;
    });
    b.sync().await;
    let bolt = product(&b, "Bolt M8", &b.owner).await;
    assert!(bolt["godown_check"]["error"].is_null(), "{bolt}");
    assert_eq!(bolt["godowns"].as_array().unwrap().len(), 1);
    assert_eq!(bolt["godown_check"]["adds_up"], true);
}

#[tokio::test]
async fn products_made_in_vahikosha_are_not_in_tally_until_linked() {
    let b = with_stock().await;
    let (st, v) = b
        .post(
            "/products",
            &b.owner,
            json!({ "name": "Bolt M8", "unit": "Nos" }),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "the name is a Tally stock item: {v}"
    );
    let (st, v) = b
        .post("/products", &b.owner, json!({ "name": "Brass Valve 15mm" }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "unit is required: {v}");
    let (st, valve) = b
        .post("/products", &b.owner, json!({
            "name": "Brass Valve 15mm", "unit": "Nos", "hsn": "8481", "gst_rate_bp": 1800, "brand": "Aqua",
            "mrp_paise": 45_000, "barcode": "8901234567890", "other_names": ["Pittale valve", " "],
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{valve}");
    assert_eq!(valve["source"], "vahikosha");
    assert_eq!(valve["tally"]["linked"], false);
    assert_eq!(valve["stock"]["state"], "none");
    assert_eq!(valve["other_names"], json!(["Pittale valve"]));
    let (st, v) = b
        .post(
            "/products",
            &b.owner,
            json!({ "name": "Brass Valve 20mm", "unit": "Nos", "barcode": "8901234567890" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "barcode already used: {v}");
    let (_, nit) = b.get("/products?stock=not_in_tally", &b.owner).await;
    assert_eq!(nit["total"], 1);

    // Searching by another name and by barcode finds it, here and in the top search box.
    let (_, found) = b.get("/products?q=Pittale", &b.owner).await;
    assert_eq!(found["total"], 1);
    let (_, found) = b.get("/search?q=8901234567890", &b.owner).await;
    assert_eq!(found["products"][0]["name"], "Brass Valve 15mm", "{found}");

    // A linked product's name comes from Tally.
    let bolt = product(&b, "Bolt M8", &b.owner).await;
    let (st, v) = b
        .patch(
            &format!("/products/{}", bolt["id"].as_str().unwrap()),
            &b.owner,
            json!({ "name": "Bolt" }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    // A stale version is refused.
    let (st, _) = b
        .patch(
            &format!("/products/{}", bolt["id"].as_str().unwrap()),
            &b.owner,
            json!({ "brand": "X", "version": 0 }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // When Tally gets a stock item of the same name, the product links to it.
    b.tally.with(|m| {
        m.add_master("STOCKITEM", "Brass Valve 15mm", "Fasteners")
            .closing = "0.00".into();
    });
    b.sync().await;
    let linked = product(&b, "Brass Valve 15mm", &b.owner).await;
    assert_eq!(linked["id"], valve["id"]);
    assert_eq!(linked["tally"]["linked"], true, "{linked}");
    assert_eq!(linked["brand"], "Aqua");
    let (_, all) = b.get("/products", &b.owner).await;
    assert_eq!(all["total"], 3, "no second product for the same item");

    // Hidden products leave the catalogue but are kept.
    let (st, _) = b
        .patch(
            &format!("/products/{}", linked["id"].as_str().unwrap()),
            &b.owner,
            json!({ "hidden": true }),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (_, all) = b.get("/products", &b.owner).await;
    assert_eq!(all["total"], 2);
    let (_, hidden) = b.get("/products?hidden=true", &b.owner).await;
    assert_eq!(hidden["total"], 1);
}

#[tokio::test]
async fn salespeople_see_stock_but_not_cost_and_cannot_change_products() {
    let b = with_stock().await;
    let (_, sales) = b.member("ravi", "Ravi", "salesperson").await;
    let (_, accountant) = b.member("asha", "Asha", "accountant").await;

    let bolt = product(&b, "Bolt M8", &sales).await;
    assert_eq!(bolt["stock"]["qty"], 10_000);
    assert!(bolt["stock"].get("value_paise").is_none(), "{bolt}");
    assert!(bolt["stock"].get("avg_cost_paise").is_none());
    assert!(bolt["godowns"][0].get("value_paise").is_none());
    let (_, list) = b.get("/products", &sales).await;
    assert!(list["summary"].get("stock_value_paise").is_none());
    assert_eq!(list["sees_cost"], false);

    let id = bolt["id"].as_str().unwrap();
    let (st, _) = b
        .patch(&format!("/products/{id}"), &sales, json!({ "brand": "X" }))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b
        .post("/products", &sales, json!({ "name": "X", "unit": "Nos" }))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // The Accountant sees cost and can add details, but cannot make new products by default.
    let bolt = product(&b, "Bolt M8", &accountant).await;
    assert_eq!(bolt["stock"]["value_paise"], 120_000);
    let (st, v) = b
        .patch(
            &format!("/products/{id}"),
            &accountant,
            json!({ "brand": "Unbrako", "pack_size": "Box of 100" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // Movements show rates only to people who may see prices (salespeople may).
    let (st, mv) = b.get(&format!("/products/{id}/movements"), &sales).await;
    assert_eq!(st, StatusCode::OK, "{mv}");
    assert_eq!(mv["linked"], true);
}

fn jpeg(n: usize) -> String {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
    v.extend(std::iter::repeat_n(7u8, n));
    B64.encode(v)
}

#[tokio::test]
async fn photos_are_added_ordered_and_hidden_never_deleted() {
    let b = with_stock().await;
    let bolt = product(&b, "Bolt M8", &b.owner).await;
    let id = bolt["id"].as_str().unwrap();
    let (st, v) = b
        .post(
            &format!("/products/{id}/photos"),
            &b.owner,
            json!({ "mime": "image/png", "data": jpeg(100), "thumb": jpeg(10) }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "says PNG but is JPEG: {v}");
    let (st, v) = b
        .post(
            &format!("/products/{id}/photos"),
            &b.owner,
            json!({ "mime": "image/jpeg", "data": jpeg(1000), "thumb": jpeg(100) }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let first = v["photos"][0]["id"].as_str().unwrap().to_string();
    let (_, v) = b
        .post(
            &format!("/products/{id}/photos"),
            &b.owner,
            json!({ "mime": "image/jpeg", "data": jpeg(2000), "thumb": jpeg(100) }),
        )
        .await;
    let second = v["photos"][1]["id"].as_str().unwrap().to_string();

    let (st, _) = b
        .get(&format!("/product-photos/{first}?size=thumb"), &b.owner)
        .await;
    assert_eq!(st, StatusCode::OK);

    // Make the second the main photo; the list shows it first.
    let (st, v) = b
        .post(
            &format!("/products/{id}/photos/{second}/first"),
            &b.owner,
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["photos"][0]["id"], second);
    let (_, list) = b.get("/products?q=Bolt", &b.owner).await;
    assert_eq!(list["products"][0]["image_id"], second);

    // Removing hides it; the photo stays in the database.
    let (_, v) = b
        .post(
            &format!("/products/{id}/photos/{second}/remove"),
            &b.owner,
            json!({}),
        )
        .await;
    assert_eq!(v["photos"].as_array().unwrap().len(), 1);
    let kept: i64 =
        b.h.state
            .db(move |s| {
                s.store.read(|c| {
                    Ok::<_, vk_server::error::ApiError>(c.query_row(
                        "SELECT COUNT(*) FROM product_image",
                        [],
                        |r| r.get(0),
                    )?)
                })
            })
            .await
            .unwrap();
    assert_eq!(kept, 2);

    // A salesperson can look at photos but not add them.
    let (_, sales) = b.member("ravi", "Ravi", "salesperson").await;
    let (st, _) = b.get(&format!("/product-photos/{first}"), &sales).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b
        .post(
            &format!("/products/{id}/photos"),
            &sales,
            json!({ "mime": "image/jpeg", "data": jpeg(10), "thumb": jpeg(10) }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Up to 8 photos.
    for _ in 0..7 {
        b.post(
            &format!("/products/{id}/photos"),
            &b.owner,
            json!({ "mime": "image/jpeg", "data": jpeg(10), "thumb": jpeg(10) }),
        )
        .await;
    }
    let (st, v) = b
        .post(
            &format!("/products/{id}/photos"),
            &b.owner,
            json!({ "mime": "image/jpeg", "data": jpeg(10), "thumb": jpeg(10) }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
}
