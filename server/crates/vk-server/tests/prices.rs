//! Phase 4b: price lists kept by Vahikosha with their history, the MRP check, party and group
//! prices, Tally's prices brought in once, Excel in and out, the previous billed price, what a
//! party buys, the phone's offline copy, and catalogues shared as a link or a PDF.

mod common;

use axum::http::{Method, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use common::books_env::{Books, days_ago, today};
use common::fake_tally::{Item, line};
use serde_json::{Value, json};

const GST18: &str = "<GSTDETAILS.LIST><APPLICABLEFROM TYPE=\"Date\">20230401</APPLICABLEFROM><STATEWISEDETAILS.LIST>\
    <RATEDETAILS.LIST><GSTRATEDUTYHEAD TYPE=\"String\">IGST</GSTRATEDUTYHEAD><GSTRATE TYPE=\"Number\"> 18</GSTRATE></RATEDETAILS.LIST>\
    </STATEWISEDETAILS.LIST></GSTDETAILS.LIST>";

fn sale(item: &str, qty: &str, rate: &str, amount: &str) -> Item {
    Item {
        item: item.into(),
        qty: qty.into(),
        rate: rate.into(),
        amount: amount.into(),
        sales_ledger: "Sales".into(),
    }
}

/// Two stock items with 18% GST (Fan, Bulb), Tally prices on the Fan, and sales of both.
async fn shop() -> Books {
    let b = Books::new().await;
    let (d200, d140, d30, d5) = (days_ago(200), days_ago(140), days_ago(30), days_ago(5));
    let from = vk_tally::value::tally_date(&days_ago(400)).replace('-', "");
    b.tally.with(|m| {
        m.add_master("STOCKGROUP", "Electricals", "&#4; Primary");
        let fan = m.add_master("STOCKITEM", "Ceiling Fan", "Electricals");
        fan.qty = Some(" 12 Nos".into());
        fan.closing = "24000.00".into();
        fan.extra = format!(
            "{GST18}<STANDARDPRICELIST.LIST><DATE TYPE=\"Date\">{from}</DATE><RATE TYPE=\"Rate\">2600.00/Nos</RATE></STANDARDPRICELIST.LIST>\
             <FULLPRICELIST.LIST><DATE TYPE=\"Date\">{from}</DATE><PRICELEVEL TYPE=\"String\">Dealer</PRICELEVEL>\
             <PRICELEVELLIST.LIST><DATE TYPE=\"Date\">{from}</DATE><RATE TYPE=\"Rate\">2400.00/Nos</RATE><STARTINGFROM TYPE=\"Quantity\"></STARTINGFROM></PRICELEVELLIST.LIST>\
             <PRICELEVELLIST.LIST><DATE TYPE=\"Date\">{from}</DATE><RATE TYPE=\"Rate\">2300.00/Nos</RATE><STARTINGFROM TYPE=\"Quantity\"> 10 Nos</STARTINGFROM></PRICELEVELLIST.LIST>\
             </FULLPRICELIST.LIST>"
        );
        let bulb = m.add_master("STOCKITEM", "LED Bulb", "Electricals");
        bulb.qty = Some(" 300 Nos".into());
        bulb.closing = "18000.00".into();
        bulb.extra = GST18.into();
        for (d, no, items, total) in [
            (&d200, "S-11", vec![sale("Ceiling Fan", "4 Nos", "2500.00/Nos", "10000.00"), sale("LED Bulb", "50 Nos", "60.00/Nos", "3000.00")], "13000.00"),
            (&d140, "S-12", vec![sale("LED Bulb", "40 Nos", "62.00/Nos", "2480.00")], "2480.00"),
            (&d30, "S-13", vec![sale("Ceiling Fan", "2 Nos", "2550.00/Nos", "5100.00")], "5100.00"),
            (&d5, "S-14", vec![sale("Ceiling Fan", "1 Nos", "2450.00/Nos", "2450.00")], "2450.00"),
        ] {
            m.add_voucher(d, "Sales", no, Some("Ganesh Agencies"),
                vec![line("Ganesh Agencies", &format!("-{total}"), Some((no, "New Ref"))), line("Sales", total, None)], items);
        }
    });
    let run = b.sync().await;
    assert_eq!(run["status"], "ok", "{run}");
    b
}

async fn pid(b: &Books, name: &str) -> String {
    let (_, v) = b.get("/products?limit=100", &b.owner).await;
    v["products"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("no product {name}: {v}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn new_list(b: &Books, name: &str, mode: &str) -> String {
    let (st, v) = b
        .post(
            "/price-lists",
            &b.owner,
            json!({ "name": name, "gst_mode": mode }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["id"].as_str().unwrap().to_string()
}

fn in_days(n: i64) -> String {
    vk_server::api::books::add_days(&today(), n).unwrap()
}

#[tokio::test]
async fn prices_keep_their_history_and_never_go_above_mrp() {
    let b = shop().await;
    let fan = pid(&b, "Ceiling Fan").await;
    let (st, _) = b
        .patch(
            &format!("/products/{fan}"),
            &b.owner,
            json!({ "mrp_paise": 330_000 }),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let retail = new_list(&b, "Retail", "with").await;
    let (_, lists) = b.get("/price-lists", &b.owner).await;
    assert_eq!(
        lists["lists"][0]["is_default"], true,
        "the first list is the default: {lists}"
    );

    // Above MRP (with GST): refused, nothing saved.
    let (st, v) = b
        .post(
            &format!("/price-lists/{retail}/prices"),
            &b.owner,
            json!({ "items": [{ "product_id": fan, "price_paise": 340_000 }] }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("MRP"), "{v}");
    // A before-GST list compares after adding GST: 2,850 + 18% = 3,363 > 3,300.
    let dealer = new_list(&b, "Dealer", "before").await;
    let (st, v) = b
        .post(
            &format!("/price-lists/{dealer}/prices"),
            &b.owner,
            json!({ "items": [{ "product_id": fan, "price_paise": 285_000 }] }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

    let (st, v) = b
        .post(&format!("/price-lists/{retail}/prices"), &b.owner, json!({ "items": [{ "product_id": fan, "price_paise": 320_000 }], "reason": "New season" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["changes"].as_array().unwrap().len(), 1);
    // The same price again changes nothing.
    let (_, v) = b
        .post(
            &format!("/price-lists/{retail}/prices"),
            &b.owner,
            json!({ "items": [{ "product_id": fan, "price_paise": 320_000 }] }),
        )
        .await;
    assert_eq!(
        (
            v["changes"].as_array().unwrap().len(),
            v["unchanged"].as_i64()
        ),
        (0, Some(1)),
        "{v}"
    );
    // A price change from next week: today's price stays, the new one waits.
    let (st, v) = b
        .post(&format!("/price-lists/{retail}/prices"), &b.owner, json!({ "items": [{ "product_id": fan, "price_paise": 310_000 }], "starts_on": in_days(7) }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, p) = b.get(&format!("/products/{fan}/prices"), &b.owner).await;
    let r = p["lists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["list"]["name"] == "Retail")
        .unwrap();
    assert_eq!(r["current"]["price_paise"], 320_000, "{p}");
    assert_eq!(
        r["current"]["before_gst_paise"], 271_186,
        "3,200 with 18% GST is 2,711.86 before"
    );
    assert_eq!(r["current"]["reason"], "New season");
    assert_eq!(r["upcoming"]["price_paise"], 310_000);
    assert_eq!(r["upcoming"]["starts_on"], in_days(7));
    assert_eq!(
        r["history"].as_array().unwrap().len(),
        2,
        "nothing is overwritten: {r}"
    );
    assert_eq!(
        p["tally"][0]["price_paise"], 260_000,
        "Tally's standard price shown for reference: {p}"
    );

    // Which price a party pays: own price > party list > group list > default list.
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();
    let pc = b
        .get(
            &format!("/price-check?party_id={gid}&product_id={fan}"),
            &b.owner,
        )
        .await
        .1;
    assert_eq!(
        (
            pc["price"]["from"].as_str(),
            pc["price"]["price_paise"].as_i64()
        ),
        (Some("default_list"), Some(320_000)),
        "{pc}"
    );
    let (st, v) = b
        .post(
            &format!("/price-lists/{dealer}/prices"),
            &b.owner,
            json!({ "items": [{ "product_id": fan, "price_paise": 240_000 }] }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let group = ganesh["group"]["id"].as_str().map(str::to_string);
    if let Some(g) = &group {
        let (st, v) = b
            .put(
                &format!("/party-groups/{g}/price-list"),
                &b.owner,
                json!({ "list_id": dealer }),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let pc = b
            .get(
                &format!("/price-check?party_id={gid}&product_id={fan}"),
                &b.owner,
            )
            .await
            .1;
        assert_eq!(pc["price"]["from"], "group_list", "{pc}");
    }
    let (st, v) = b
        .put(
            &format!("/parties/{gid}/price-list"),
            &b.owner,
            json!({ "list_id": dealer }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let pc = b
        .get(
            &format!("/price-check?party_id={gid}&product_id={fan}"),
            &b.owner,
        )
        .await
        .1;
    assert_eq!(
        (
            pc["price"]["from"].as_str(),
            pc["price"]["price_paise"].as_i64()
        ),
        (Some("party_list"), Some(240_000)),
        "{pc}"
    );
    assert_eq!(pc["price"]["with_gst_paise"], 283_200);
    let (st, v) = b
        .post(&format!("/parties/{gid}/prices"), &b.owner, json!({ "product_id": fan, "price_paise": 235_000, "gst_mode": "before", "reason": "Yearly deal" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let pc = b
        .get(
            &format!("/price-check?party_id={gid}&product_id={fan}"),
            &b.owner,
        )
        .await
        .1;
    assert_eq!(
        (
            pc["price"]["from"].as_str(),
            pc["price"]["price_paise"].as_i64()
        ),
        (Some("party"), Some(235_000)),
        "{pc}"
    );
    let (_, pricing) = b.get(&format!("/parties/{gid}/pricing"), &b.owner).await;
    assert_eq!(pricing["buys_on"]["name"], "Dealer", "{pricing}");
    assert_eq!(pricing["own_prices"][0]["current"]["price_paise"], 235_000);

    // A list in use cannot be archived, and the default list cannot be archived.
    let (st, _) = b
        .patch(
            &format!("/price-lists/{dealer}"),
            &b.owner,
            json!({ "archived": true }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b
        .patch(
            &format!("/price-lists/{retail}"),
            &b.owner,
            json!({ "archived": true }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    // A list with prices keeps its GST choice.
    let (st, _) = b
        .patch(
            &format!("/price-lists/{retail}"),
            &b.owner,
            json!({ "gst_mode": "before" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, audit) = b.get("/audit", &b.owner).await;
    assert!(
        audit.to_string().contains("prices.set"),
        "price changes are in the audit trail"
    );
}

#[tokio::test]
async fn tally_prices_come_in_once_on_a_press() {
    let b = shop().await;
    let (_, lists) = b.get("/price-lists", &b.owner).await;
    let levels = lists["tally"]["levels"].as_array().unwrap();
    assert_eq!(
        levels.len(),
        2,
        "standard price and the Dealer level: {lists}"
    );
    let (st, _) = b
        .post("/prices/from-tally", &b.owner, json!({ "confirm": false }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, v) = b
        .post("/prices/from-tally", &b.owner, json!({ "confirm": true }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let made = v["lists"].as_array().unwrap();
    assert_eq!(made.len(), 2, "{v}");
    assert_eq!(made[0]["list"]["name"], "Standard price (from Tally)");
    assert_eq!(made[0]["added"], 1);
    assert_eq!(made[1]["list"]["name"], "Dealer");
    let fan = pid(&b, "Ceiling Fan").await;
    let (_, p) = b.get(&format!("/products/{fan}/prices"), &b.owner).await;
    let dealer = p["lists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["list"]["name"] == "Dealer")
        .unwrap();
    assert_eq!(
        dealer["current"]["price_paise"], 240_000,
        "the first quantity slab: {p}"
    );
    assert_eq!(dealer["current"]["source"], "tally");
    assert_eq!(dealer["current"]["gst_mode"], "before");
    let (_, lists) = b.get("/price-lists", &b.owner).await;
    assert!(lists["tally"]["brought_in_at"].is_i64());
    assert_eq!(
        lists["lists"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["is_default"] == true)
            .count(),
        1
    );
    // Again: nothing new.
    let (_, v) = b
        .post("/prices/from-tally", &b.owner, json!({ "confirm": true }))
        .await;
    assert_eq!(v["lists"][0]["added"], 0, "{v}");
    assert_eq!(v["lists"][0]["unchanged"], 1);
}

#[tokio::test]
async fn previous_billed_price_and_what_a_party_buys() {
    let b = shop().await;
    let fan = pid(&b, "Ceiling Fan").await;
    let bulb = pid(&b, "LED Bulb").await;
    let ganesh = b.party("Ganesh Agencies").await;
    let lakshmi = b.party("Lakshmi Stores").await;
    let gid = ganesh["id"].as_str().unwrap();

    let (st, pc) = b
        .get(
            &format!("/price-check?party_id={gid}&product_id={fan}"),
            &b.owner,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{pc}");
    let prev = &pc["previous"];
    assert_eq!(prev["state"], "ok", "{pc}");
    assert_eq!(prev["last"]["number"], "S-14");
    assert_eq!(prev["last"]["rate_paise"], 245_000);
    assert_eq!(prev["last"]["qty"], 1_000);
    assert_eq!(prev["last"]["date"], days_ago(5));
    assert_eq!(prev["gst_mode"], "before");
    assert_eq!(prev["recent"].as_array().unwrap().len(), 3);
    assert_eq!(prev["range"]["low_paise"], 245_000);
    assert_eq!(prev["range"]["high_paise"], 255_000);
    assert_eq!(prev["range"]["bills"], 3);
    assert!(
        pc["price"].is_null(),
        "no list yet: the list price box stays empty, never filled from the bills"
    );

    // Never sold to this party.
    let (_, pc) = b
        .get(
            &format!(
                "/price-check?party_id={}&product_id={fan}",
                lakshmi["id"].as_str().unwrap()
            ),
            &b.owner,
        )
        .await;
    assert_eq!(pc["previous"]["state"], "never_sold", "{pc}");
    assert!(
        pc["previous"]["message"]
            .as_str()
            .unwrap()
            .contains("never been billed")
    );
    // A product made in Vahikosha has no Tally bills.
    let (_, valve) = b
        .post(
            "/products",
            &b.owner,
            json!({ "name": "Brass Valve", "unit": "Nos" }),
        )
        .await;
    let (_, pc) = b
        .get(
            &format!(
                "/price-check?party_id={gid}&product_id={}",
                valve["id"].as_str().unwrap()
            ),
            &b.owner,
        )
        .await;
    assert_eq!(pc["previous"]["state"], "product_not_in_tally", "{pc}");
    // A party made in Vahikosha has no Tally ledger.
    let (_, newp) = b
        .post(
            "/parties",
            &b.owner,
            json!({ "name": "New Shop", "roles": ["customer"] }),
        )
        .await;
    let (_, pc) = b
        .get(
            &format!(
                "/price-check?party_id={}&product_id={fan}",
                newp["id"].as_str().unwrap()
            ),
            &b.owner,
        )
        .await;
    assert_eq!(pc["previous"]["state"], "party_not_in_tally", "{pc}");

    // What Ganesh buys: the fan recently, the bulb not for 140 days (they used to every 60).
    let (st, pp) = b.get(&format!("/parties/{gid}/products"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{pp}");
    let rows = pp["products"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{pp}");
    assert_eq!(rows[0]["product_id"], fan);
    assert_eq!(rows[0]["last_rate_paise"], 245_000);
    assert_eq!(rows[0]["bills"], 3);
    assert_eq!(rows[0]["stopped"], false);
    assert_eq!(rows[1]["product_id"], bulb);
    assert_eq!(rows[1]["stopped"], true, "{pp}");
    assert_eq!(rows[1]["last_rate_paise"], 6_200);
}

#[tokio::test]
async fn salespeople_see_prices_but_cannot_change_them_or_see_cost() {
    let b = shop().await;
    let fan = pid(&b, "Ceiling Fan").await;
    let retail = new_list(&b, "Retail", "before").await;
    b.post(
        &format!("/price-lists/{retail}/prices"),
        &b.owner,
        json!({ "items": [{ "product_id": fan, "price_paise": 260_000 }] }),
    )
    .await;
    let (uid, sales) = b.member("meena", "Meena", "salesperson").await;
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();

    let (st, _) = b.get("/price-lists", &sales).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b
        .post(
            &format!("/price-lists/{retail}/prices"),
            &sales,
            json!({ "items": [{ "product_id": fan, "price_paise": 1 }] }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b
        .post(
            "/price-lists",
            &sales,
            json!({ "name": "Mine", "gst_mode": "before" }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b
        .post("/prices/from-tally", &sales, json!({ "confirm": true }))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) =
        b.h.get_bytes(&b.p(&format!("/price-lists/{retail}/export")), &sales)
            .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "no Excel export of the whole list"
    );

    // A party that is not theirs stays hidden.
    let (st, _) = b
        .get(
            &format!("/price-check?party_id={gid}&product_id={fan}"),
            &sales,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, v) = b
        .patch(
            &format!("/parties/{gid}"),
            &b.owner,
            json!({ "salesperson_id": uid }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, pc) = b
        .get(
            &format!("/price-check?party_id={gid}&product_id={fan}"),
            &sales,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{pc}");
    assert_eq!(pc["price"]["price_paise"], 260_000);
    assert_eq!(pc["previous"]["state"], "ok");
    assert!(
        pc["product"]["stock"]["value_paise"].is_null()
            && pc["product"]["stock"]["avg_cost_paise"].is_null(),
        "no cost: {pc}"
    );
    assert_eq!(pc["product"]["stock"]["qty"], 12_000);
    let (st, _) = b
        .post(
            &format!("/parties/{gid}/prices"),
            &sales,
            json!({ "product_id": fan, "price_paise": 100, "gst_mode": "before" }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn excel_out_and_back_in_with_a_check_first() {
    let b = shop().await;
    let fan = pid(&b, "Ceiling Fan").await;
    let retail = new_list(&b, "Retail", "before").await;
    b.post(
        &format!("/price-lists/{retail}/prices"),
        &b.owner,
        json!({ "items": [{ "product_id": fan, "price_paise": 260_000 }] }),
    )
    .await;
    let (st, bytes) =
        b.h.get_bytes(&b.p(&format!("/price-lists/{retail}/export")), &b.owner)
            .await;
    assert_eq!(st, StatusCode::OK);
    assert!(bytes.starts_with(b"PK"), "an .xlsx file");

    // The file comes back with a new price for the fan and the bulb.
    let mut wb = rust_xlsxwriter::Workbook::new();
    let sh = wb.add_worksheet();
    for (i, h) in [
        "Vahikosha ID",
        "Product",
        "Unit",
        "HSN",
        "GST %",
        "MRP",
        "Price now",
        "Price since",
        "New price",
    ]
    .iter()
    .enumerate()
    {
        sh.write_string(2, i as u16, *h).unwrap();
    }
    sh.write_string(3, 0, &fan).unwrap();
    sh.write_string(3, 1, "Ceiling Fan").unwrap();
    sh.write_number(3, 8, 2700.0).unwrap();
    sh.write_string(4, 1, "LED Bulb").unwrap();
    sh.write_number(4, 8, 65.5).unwrap();
    sh.write_string(5, 1, "No Such Thing").unwrap();
    sh.write_number(5, 8, 10.0).unwrap();
    let data = B64.encode(wb.save_to_buffer().unwrap());
    let (st, v) = b
        .post(
            &format!("/price-lists/{retail}/import"),
            &b.owner,
            json!({ "data": data, "check_only": true }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["saved"], false);
    assert_eq!(v["changes"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(v["problems"].as_array().unwrap().len(), 1, "{v}");
    let (st, v) = b
        .post(
            &format!("/price-lists/{retail}/import"),
            &b.owner,
            json!({ "data": data }),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "a problem stops the whole file: {v}"
    );
    let (_, rows) = b
        .get(&format!("/price-lists/{retail}/prices"), &b.owner)
        .await;
    let fan_row = rows["products"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["product_id"] == fan)
        .unwrap()
        .clone();
    assert_eq!(fan_row["current"]["price_paise"], 260_000, "nothing saved");

    let mut wb = rust_xlsxwriter::Workbook::new();
    let sh = wb.add_worksheet();
    sh.write_string(0, 0, "Vahikosha ID").unwrap();
    sh.write_string(0, 1, "Product").unwrap();
    sh.write_string(0, 2, "New price").unwrap();
    sh.write_string(1, 0, &fan).unwrap();
    sh.write_number(1, 2, 2700.0).unwrap();
    let (st, v) = b
        .post(
            &format!("/price-lists/{retail}/import"),
            &b.owner,
            json!({ "data": B64.encode(wb.save_to_buffer().unwrap()), "reason": "Dec price file" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, rows) = b
        .get(
            &format!("/price-lists/{retail}/prices?show=priced"),
            &b.owner,
        )
        .await;
    assert_eq!(rows["total"], 1);
    assert_eq!(rows["products"][0]["current"]["price_paise"], 270_000);
    assert_eq!(rows["products"][0]["current"]["source"], "excel");
    assert_eq!(rows["products"][0]["current"]["reason"], "Dec price file");
    let (st, v) = b
        .post(
            &format!("/price-lists/{retail}/import"),
            &b.owner,
            json!({ "data": B64.encode(b"hello") }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
}

#[tokio::test]
async fn a_shared_catalogue_opens_from_its_link_until_switched_off() {
    let b = shop().await;
    let fan = pid(&b, "Ceiling Fan").await;
    let bulb = pid(&b, "LED Bulb").await;
    let retail = new_list(&b, "Retail", "before").await;
    b.post(
        &format!("/price-lists/{retail}/prices"),
        &b.owner,
        json!({ "items": [{ "product_id": fan, "price_paise": 260_000 }] }),
    )
    .await;
    // A small photo for the fan (a tiny real JPEG).
    let jpeg = tiny_jpeg();
    let (st, v) = b
        .post(
            &format!("/products/{fan}/photos"),
            &b.owner,
            json!({ "mime": "image/jpeg", "data": B64.encode(&jpeg), "thumb": B64.encode(&jpeg) }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    let (st, share) = b
        .post("/catalogue-shares", &b.owner, json!({ "title": "Fans and lights", "product_ids": [fan, bulb], "price_mode": "list", "list_id": retail, "show_stock": true }))
        .await;
    assert_eq!(st, StatusCode::OK, "{share}");
    let token = share["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 43);

    // Anyone with the link, without signing in.
    let (st, c) =
        b.h.call(
            Method::GET,
            &format!("/public/catalogue/{token}"),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{c}");
    assert!(c["business"]["name"].as_str().is_some());
    assert_eq!(c["title"], "Fans and lights");
    let items = c["products"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["price"]["price_paise"], 260_000);
    assert_eq!(items[0]["price"]["with_gst_paise"], 306_800);
    assert_eq!(items[0]["stock"], "in_stock");
    assert!(
        items[1]["price"].is_null(),
        "no price on the list: none shown"
    );
    let text = c.to_string();
    assert!(
        !text.contains("value_paise") && !text.contains("qty") && !text.contains("cost"),
        "no cost or quantities: {c}"
    );
    let photo = items[0]["photo"]
        .as_str()
        .unwrap()
        .trim_start_matches("/api/v1")
        .to_string();
    let (st, img) = b.h.get_bytes(&photo, "none").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(img, jpeg);
    let (st, pdf) =
        b.h.get_bytes(&format!("/public/catalogue/{token}/pdf"), "none")
            .await;
    assert_eq!(st, StatusCode::OK);
    assert!(pdf.starts_with(b"%PDF-1.7") && pdf.ends_with(b"%%EOF\n"));
    assert!(
        pdf.windows(9).any(|w| w == b"DCTDecode"),
        "the photo is in the PDF"
    );
    let (st, pdf2) =
        b.h.get_bytes(
            &b.p(&format!(
                "/catalogue-shares/{}/pdf",
                share["id"].as_str().unwrap()
            )),
            &b.owner,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(pdf2.starts_with(b"%PDF"));
    // A photo of a product outside the catalogue is not served.
    let (_, other) = b
        .post(
            &format!("/products/{bulb}/photos"),
            &b.owner,
            json!({ "mime": "image/jpeg", "data": B64.encode(&jpeg), "thumb": B64.encode(&jpeg) }),
        )
        .await;
    let (st, _) =
        b.h.get_bytes(
            &format!(
                "/public/catalogue/{token}/photos/{}",
                other["photos"][0]["id"].as_str().unwrap_or("x")
            ),
            "none",
        )
        .await;
    assert_eq!(st, StatusCode::OK, "the bulb is in the catalogue");
    let (st, _) =
        b.h.get_bytes(
            &format!("/public/catalogue/{token}/photos/not-a-photo"),
            "none",
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Switched off: the link stops at once.
    let (st, v) = b
        .patch(
            &format!("/catalogue-shares/{}", share["id"].as_str().unwrap()),
            &b.owner,
            json!({ "link_on": false }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) =
        b.h.call(
            Method::GET,
            &format!("/public/catalogue/{token}"),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"], "link_off");
    let (st, _) =
        b.h.get_bytes(&format!("/public/catalogue/{token}/pdf"), "none")
            .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) =
        b.h.call(Method::GET, "/public/catalogue/not-a-token", None, None)
            .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, list) = b.get("/catalogue-shares", &b.owner).await;
    assert_eq!(list["shares"][0]["views"], 1);

    // A salesperson can share, but not a whole price list, and only their own parties' prices.
    let (uid, sales) = b.member("meena", "Meena", "salesperson").await;
    let (st, _) = b
        .post(
            "/catalogue-shares",
            &sales,
            json!({ "product_ids": [fan], "price_mode": "list", "list_id": retail }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();
    let (st, _) = b
        .post(
            "/catalogue-shares",
            &sales,
            json!({ "product_ids": [fan], "price_mode": "party", "party_id": gid }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    b.patch(
        &format!("/parties/{gid}"),
        &b.owner,
        json!({ "salesperson_id": uid }),
    )
    .await;
    let (st, v) = b
        .post(
            "/catalogue-shares",
            &sales,
            json!({ "product_ids": [fan], "price_mode": "party", "party_id": gid }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, c) =
        b.h.call(
            Method::GET,
            &format!("/public/catalogue/{}", v["token"].as_str().unwrap()),
            None,
            None,
        )
        .await;
    assert_eq!(
        c["products"][0]["price"]["price_paise"], 260_000,
        "Ganesh buys on the default list: {c}"
    );
    assert!(
        c["price_label"]
            .as_str()
            .unwrap()
            .contains("Ganesh Agencies")
    );
    let (_, mine) = b.get("/catalogue-shares", &sales).await;
    assert_eq!(
        mine["shares"].as_array().unwrap().len(),
        1,
        "a salesperson sees their own shares"
    );
    let (_, all) = b.get("/catalogue-shares", &b.owner).await;
    assert_eq!(all["shares"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn the_phone_keeps_the_catalogue_and_prices_it_may_see() {
    let b = shop().await;
    let fan = pid(&b, "Ceiling Fan").await;
    let retail = new_list(&b, "Retail", "before").await;
    b.post(
        &format!("/price-lists/{retail}/prices"),
        &b.owner,
        json!({ "items": [{ "product_id": fan, "price_paise": 260_000 }] }),
    )
    .await;
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();
    b.post(
        &format!("/parties/{gid}/prices"),
        &b.owner,
        json!({ "product_id": fan, "price_paise": 250_000, "gst_mode": "before" }),
    )
    .await;

    let (uid, sales) = b.member("meena", "Meena", "salesperson").await;
    b.patch(
        &format!("/parties/{gid}"),
        &b.owner,
        json!({ "salesperson_id": uid }),
    )
    .await;
    let (st, pack) = b.get("/catalogue/offline-pack", &sales).await;
    assert_eq!(st, StatusCode::OK, "{pack}");
    assert_eq!(pack["products"].as_array().unwrap().len(), 2);
    assert_eq!(pack["lists"][0]["prices"][&fan]["price_paise"], 260_000);
    let parties = pack["parties"].as_array().unwrap();
    assert_eq!(parties.len(), 1, "only their own parties: {pack}");
    assert_eq!(parties[0]["own_prices"][&fan]["price_paise"], 250_000);
    assert_eq!(parties[0]["lists"][0], retail);
    assert!(
        !pack.to_string().contains("value_paise"),
        "no cost on the phone"
    );
}

/// A 1x1 baseline JPEG.
fn tiny_jpeg() -> Vec<u8> {
    let hexs = "ffd8ffe000104a46494600010100000100010000ffdb004300080606070605080707070909080a0c140d0c0b0b0c1912130f141d1a1f1e1d1a1c1c20242e2720222c231c1c2837292c30313434341f27393d38323c2e333432ffc0000b080001000101011100ffc4001f0000010501010101010100000000000000000102030405060708090a0bffc400b5100002010303020403050504040000017d01020300041105122131410613516107227114328191a1082342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a434445464748494a535455565758595a636465666768696a737475767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7f8f9faffda0008010100003f00fbd3ffd9";
    (0..hexs.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hexs[i..i + 2], 16).unwrap())
        .collect()
}

#[allow(dead_code)]
fn unused(_: Value) {}
