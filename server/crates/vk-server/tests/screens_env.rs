//! A demo business for screenshots of the web app (not part of the normal test run).
//! Run: cargo test -p vk-server --test screens_env -- --ignored --nocapture
//! It serves the API on 127.0.0.1:8480 (where `npm run dev` sends its calls) for 20 minutes
//! and writes the sign-in tokens to $VK_SCREENS_OUT (default ./screens-env.json).
//! Every name and number here is made up.

mod common;

use axum::http::StatusCode;
use common::books_env::{Books, days_ago};
use common::fake_tally::{Batch, Item, line};
use serde_json::json;

const GST18: &str = "<GSTDETAILS.LIST><APPLICABLEFROM TYPE=\"Date\">20230401</APPLICABLEFROM><STATEWISEDETAILS.LIST>\
    <RATEDETAILS.LIST><GSTRATEDUTYHEAD TYPE=\"String\">IGST</GSTRATEDUTYHEAD><GSTRATE TYPE=\"Number\"> 18</GSTRATE></RATEDETAILS.LIST>\
    </STATEWISEDETAILS.LIST></GSTDETAILS.LIST>";

/// Tally's standard selling price, and a Dealer price level when given (before GST).
fn tally_prices(from: &str, unit: &str, standard: &str, dealer: Option<&str>) -> String {
    let mut x = format!(
        "{GST18}<STANDARDPRICELIST.LIST><DATE TYPE=\"Date\">{from}</DATE><RATE TYPE=\"Rate\">{standard}/{unit}</RATE></STANDARDPRICELIST.LIST>"
    );
    if let Some(d) = dealer {
        x.push_str(&format!(
            "<FULLPRICELIST.LIST><DATE TYPE=\"Date\">{from}</DATE><PRICELEVEL TYPE=\"String\">Dealer</PRICELEVEL>\
             <PRICELEVELLIST.LIST><DATE TYPE=\"Date\">{from}</DATE><RATE TYPE=\"Rate\">{d}/{unit}</RATE><STARTINGFROM TYPE=\"Quantity\"></STARTINGFROM></PRICELEVELLIST.LIST>\
             </FULLPRICELIST.LIST>"
        ));
    }
    x
}

#[tokio::test]
#[ignore]
async fn demo_business_for_screenshots() {
    let b = Books::new().await;
    let more = [
        ("Sri Durga Hardware", "Sundry Debtors", 120, "48500.00"),
        ("Kaveri Paints", "Mysuru Dealers", 75, "36200.00"),
        ("Nandi Electricals", "Sundry Debtors", 50, "22750.00"),
        ("Hampi Tiles", "Sundry Debtors", 20, "15400.00"),
        ("Chamundi Traders", "Mysuru Dealers", 5, "9800.00"),
    ];
    b.tally.with(|m| {
        for (name, group, age, amt) in more {
            m.add_master("LEDGER", name, group).closing = format!("-{amt}");
            let d = days_ago(age);
            let bill = format!("S-{}", 100 + age);
            m.add_voucher(
                &d,
                "Sales",
                &bill,
                Some(name),
                vec![
                    line(name, &format!("-{amt}"), Some((&bill, "New Ref"))),
                    line("Sales", amt, None),
                ],
                vec![],
            );
        }
        // Receipts over the last month, for the collections chart.
        for (i, (age, amt)) in [
            (28, "6000.00"),
            (21, "12500.00"),
            (14, "4000.00"),
            (9, "8000.00"),
            (6, "9000.00"),
            (3, "5200.00"),
            (1, "7300.00"),
        ]
        .iter()
        .enumerate()
        {
            let name = more[i % more.len()].0;
            let d = days_ago(*age);
            let no = format!("R-{}", i + 1);
            m.add_voucher(
                &d,
                "Receipt",
                &no,
                Some(name),
                vec![
                    line(
                        name,
                        amt,
                        Some((&format!("S-{}", 100 + more[i % more.len()].2), "Agst Ref")),
                    ),
                    line("Cash", &format!("-{amt}"), None),
                ],
                vec![],
            );
        }
    });
    let run = b.sync().await;
    assert_eq!(run["status"], "ok", "{run}");

    let (ravi, ravi_t) = b.member("ravi", "Ravi Kumar", "collection_executive").await;
    let (_, g) = b
        .post("/party-groups", &b.owner, json!({ "name": "Key accounts" }))
        .await;
    let (_, t) = b
        .post("/territories", &b.owner, json!({ "name": "Mysuru North" }))
        .await;
    for name in ["Ganesh Agencies", "Kaveri Paints", "Chamundi Traders"] {
        let p = b.party(name).await;
        let (st, v) = b
            .patch(&format!("/parties/{}", p["id"].as_str().unwrap()), &b.owner,
                json!({ "version": p["version"], "collector_id": ravi, "group_id": g["id"], "territory_id": t["id"] }))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();
    b.post(&format!("/parties/{gid}/contacts"), &b.owner, json!({ "name": "Prakash G", "designation": "Proprietor", "mobile": "9845012345", "is_primary": true })).await;
    let today = common::books_env::today();
    for body in [
        json!({ "party_id": gid, "kind": "promise", "promise_paise": 2_000_000, "promise_date": today, "note": "Will pay by cheque" }),
        json!({ "party_id": gid, "kind": "call", "note": "Asked for the statement of S-1", "next_date": today }),
        json!({ "party_id": b.party("Kaveri Paints").await["id"], "kind": "dispute", "bill": "S-175", "note": "Says 2 tins were damaged" }),
        json!({ "party_id": b.party("Sri Durga Hardware").await["id"], "kind": "promise", "promise_paise": 1_000_000, "promise_date": days_ago(3) }),
    ] {
        let (st, v) = b.post("/follow-ups", &b.owner, body).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    // Phase 3b: money entries in each state, one already in Tally.
    let (st, v) = b
        .put("/tally/push", &b.owner, json!({ "enabled": true }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let kaveri = b.party("Kaveri Paints").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let chamundi = b.party("Chamundi Traders").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut made = vec![];
    for (token, body) in [
        (
            &ravi_t,
            json!({ "kind": "receipt", "party_id": gid, "amount_paise": 1_500_000, "mode": "cash", "allocations": [{ "bill": "S-1", "amount_paise": 1_500_000 }], "submit": true, "narration": "Paid at shop" }),
        ),
        (
            &ravi_t,
            json!({ "kind": "receipt", "party_id": kaveri, "amount_paise": 1_200_000, "mode": "cheque", "reference": "004512", "submit": true }),
        ),
        (
            &ravi_t,
            json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 45_000, "mode": "cash", "submit": true, "narration": "Bike fuel, Mysuru North round" }),
        ),
        (
            &b.owner,
            json!({ "kind": "receipt", "party_id": chamundi, "amount_paise": 500_000, "mode": "upi", "cash_bank_ledger": "HDFC Bank", "reference": "UPI 4419", "submit": true }),
        ),
        (
            &b.owner,
            json!({ "kind": "payment", "party_id": b.party("Shree Metals").await["id"], "amount_paise": 2_500_000, "mode": "bank", "cash_bank_ledger": "HDFC Bank", "reference": "NEFT 88213" }),
        ),
    ] {
        let (st, e) = b.post("/money/entries", token, body).await;
        assert_eq!(st, StatusCode::OK, "{e}");
        made.push(e["id"].as_str().unwrap().to_string());
    }
    let (st, e) = b
        .post(
            &format!("/money/entries/{}/push", made[3]),
            &b.owner,
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(
        vk_connector::push::run(&b.pc.client, &b.pc.server)
            .await
            .unwrap(),
        1
    );

    // Phase 4: products, godowns, batches with expiry, sales lines and photos.
    let soon = vk_tally::value::tally_date(&vk_server::api::books::add_days(&today, 21).unwrap());
    let later = vk_tally::value::tally_date(&vk_server::api::books::add_days(&today, 240).unwrap());
    let gone = vk_tally::value::tally_date(&days_ago(12));
    let stock = [
        ("Asian Royale Emulsion 4L", "Paints", " 36 Ltr", "51840.00"),
        ("Asian Royale Emulsion 20L", "Paints", " 8 Ltr", "46400.00"),
        ("GI Bolt M8 x 50", "Fasteners", " 2400 Nos", "14400.00"),
        ("CPVC Pipe 1 inch 3m", "Plumbing", " 140 Nos", "39200.00"),
        ("Brass Gate Valve 15mm", "Plumbing", " 6 Nos", "2700.00"),
        ("Modular Switch 6A", "Electricals", " 0 Nos", "0.00"),
        ("Vitrified Tile 600x600", "Tiles", " 950 Nos", "171000.00"),
        ("Wall Putty 40kg", "Paints", " 22 Bag", "15400.00"),
    ];
    b.tally.with(|m| {
        for g in ["Paints", "Fasteners", "Plumbing", "Electricals", "Tiles"] {
            m.add_master("STOCKGROUP", g, "&#4; Primary");
        }
        for g in ["Main Location", "Mysuru Godown", "Hunsur Branch"] {
            m.add_master("GODOWN", g, "&#4; Primary");
        }
        let from = vk_tally::value::tally_date(&days_ago(300)).replace('-', "");
        let prices = |name: &str| match name {
            "Asian Royale Emulsion 4L" => tally_prices(&from, "Ltr", "1750.00", Some("1620.00")),
            "Asian Royale Emulsion 20L" => tally_prices(&from, "Ltr", "8400.00", Some("7900.00")),
            "GI Bolt M8 x 50" => tally_prices(&from, "Nos", "10.00", Some("9.00")),
            "CPVC Pipe 1 inch 3m" => tally_prices(&from, "Nos", "340.00", Some("310.00")),
            "Brass Gate Valve 15mm" => tally_prices(&from, "Nos", "560.00", None),
            "Modular Switch 6A" => tally_prices(&from, "Nos", "95.00", None),
            "Vitrified Tile 600x600" => tally_prices(&from, "Nos", "260.00", Some("240.00")),
            _ => tally_prices(&from, "Bag", "850.00", None),
        };
        for (name, group, q, v) in stock {
            let x = m.add_master("STOCKITEM", name, group);
            x.qty = Some(q.into());
            x.closing = v.into();
            x.extra = prices(name);
        }
        let batch = |item: &str,
                     godown: &str,
                     batch: &str,
                     qty: &str,
                     value: &str,
                     expiry: Option<&str>| Batch {
            item: item.into(),
            godown: godown.into(),
            batch: batch.into(),
            qty: qty.into(),
            value: value.into(),
            expiry: expiry.map(str::to_string),
        };
        m.batches = vec![
            batch(
                "Asian Royale Emulsion 4L",
                "Main Location",
                "AR-2411",
                "20 Ltr",
                "28800.00",
                Some(&later),
            ),
            batch(
                "Asian Royale Emulsion 4L",
                "Mysuru Godown",
                "AR-2405",
                "16 Ltr",
                "23040.00",
                Some(&soon),
            ),
            batch(
                "Asian Royale Emulsion 20L",
                "Main Location",
                "AR20-2410",
                "8 Ltr",
                "46400.00",
                Some(&later),
            ),
            batch(
                "GI Bolt M8 x 50",
                "Main Location",
                "Primary Batch",
                "1800 Nos",
                "10800.00",
                None,
            ),
            batch(
                "GI Bolt M8 x 50",
                "Hunsur Branch",
                "Primary Batch",
                "600 Nos",
                "3600.00",
                None,
            ),
            batch(
                "CPVC Pipe 1 inch 3m",
                "Mysuru Godown",
                "Primary Batch",
                "140 Nos",
                "39200.00",
                None,
            ),
            batch(
                "Brass Gate Valve 15mm",
                "Main Location",
                "Primary Batch",
                "6 Nos",
                "2700.00",
                None,
            ),
            batch(
                "Vitrified Tile 600x600",
                "Main Location",
                "Primary Batch",
                "700 Nos",
                "126000.00",
                None,
            ),
            batch(
                "Vitrified Tile 600x600",
                "Hunsur Branch",
                "Primary Batch",
                "250 Nos",
                "45000.00",
                None,
            ),
            batch(
                "Wall Putty 40kg",
                "Main Location",
                "WP-2403",
                "4 Bag",
                "2800.00",
                Some(&gone),
            ),
            batch(
                "Wall Putty 40kg",
                "Main Location",
                "WP-2409",
                "18 Bag",
                "12600.00",
                Some(&later),
            ),
        ];
        let item = |name: &str, q: &str, rate: &str, amount: &str| Item {
            item: name.into(),
            qty: q.into(),
            rate: rate.into(),
            amount: amount.into(),
            sales_ledger: "Sales".into(),
        };
        for (age, party, no, it, total) in [
            (
                40,
                "Kaveri Paints",
                "S-201",
                item(
                    "Asian Royale Emulsion 4L",
                    "12 Ltr",
                    "1650.00/Ltr",
                    "19800.00",
                ),
                "19800.00",
            ),
            (
                18,
                "Ganesh Agencies",
                "S-214",
                item(
                    "Asian Royale Emulsion 4L",
                    "8 Ltr",
                    "1700.00/Ltr",
                    "13600.00",
                ),
                "13600.00",
            ),
            (
                9,
                "Sri Durga Hardware",
                "S-222",
                item("GI Bolt M8 x 50", "500 Nos", "9.50/Nos", "4750.00"),
                "4750.00",
            ),
            (
                4,
                "Hampi Tiles",
                "S-229",
                item(
                    "Vitrified Tile 600x600",
                    "120 Nos",
                    "245.00/Nos",
                    "29400.00",
                ),
                "29400.00",
            ),
            (
                95,
                "Ganesh Agencies",
                "S-150",
                item(
                    "Asian Royale Emulsion 4L",
                    "16 Ltr",
                    "1600.00/Ltr",
                    "25600.00",
                ),
                "25600.00",
            ),
            (
                60,
                "Ganesh Agencies",
                "S-178",
                item(
                    "Asian Royale Emulsion 4L",
                    "12 Ltr",
                    "1650.00/Ltr",
                    "19800.00",
                ),
                "19800.00",
            ),
            (
                210,
                "Ganesh Agencies",
                "S-102",
                item("Wall Putty 40kg", "10 Bag", "780.00/Bag", "7800.00"),
                "7800.00",
            ),
            (
                180,
                "Ganesh Agencies",
                "S-118",
                item("Wall Putty 40kg", "8 Bag", "790.00/Bag", "6320.00"),
                "6320.00",
            ),
            (
                150,
                "Ganesh Agencies",
                "S-131",
                item("Wall Putty 40kg", "12 Bag", "800.00/Bag", "9600.00"),
                "9600.00",
            ),
            (
                25,
                "Ganesh Agencies",
                "S-210",
                item("CPVC Pipe 1 inch 3m", "30 Nos", "305.00/Nos", "9150.00"),
                "9150.00",
            ),
            (
                70,
                "Ganesh Agencies",
                "S-170",
                item("GI Bolt M8 x 50", "1000 Nos", "9.20/Nos", "9200.00"),
                "9200.00",
            ),
            (
                11,
                "Ganesh Agencies",
                "S-219",
                item("GI Bolt M8 x 50", "800 Nos", "9.00/Nos", "7200.00"),
                "7200.00",
            ),
        ] {
            let d = days_ago(age);
            m.add_voucher(
                &d,
                "Sales",
                no,
                Some(party),
                vec![
                    line(party, &format!("-{total}"), Some((no, "New Ref"))),
                    line("Sales", total, None),
                ],
                vec![it],
            );
        }
    });
    let run = b.sync().await;
    assert_eq!(run["status"], "ok", "{run}");
    let (_, list) = b.get("/products?limit=100", &b.owner).await;
    let pid = |name: &str| {
        list["products"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (_, cat) = b
        .post(
            "/product-categories",
            &b.owner,
            json!({ "name": "Interior paints" }),
        )
        .await;
    for (name, body) in [
        (
            "Asian Royale Emulsion 4L",
            json!({ "brand": "Asian Paints", "category_id": cat["id"], "pack_size": "4 Ltr tin", "mrp_paise": 245_000, "min_stock_qty": 40_000, "other_names": ["Royale 4", "Royale bili"], "description": "Interior emulsion, smooth finish. Shade card at the counter." }),
        ),
        (
            "Asian Royale Emulsion 20L",
            json!({ "brand": "Asian Paints", "category_id": cat["id"], "pack_size": "20 Ltr bucket", "mrp_paise": 1_120_000 }),
        ),
        (
            "Brass Gate Valve 15mm",
            json!({ "brand": "Zoloto", "min_stock_qty": 10_000, "mrp_paise": 78_000 }),
        ),
        (
            "Modular Switch 6A",
            json!({ "brand": "Anchor", "min_stock_qty": 50_000, "pack_size": "Box of 20" }),
        ),
        (
            "GI Bolt M8 x 50",
            json!({ "pack_size": "Box of 100", "barcode": "8904001200508" }),
        ),
    ] {
        let (st, v) = b
            .patch(&format!("/products/{}", pid(name)), &b.owner, body)
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let (st, v) = b
        .post("/products", &b.owner, json!({ "name": "Weatherproof Exterior 10L", "unit": "Ltr", "hsn": "3209", "gst_rate_bp": 1800, "brand": "Asian Paints", "pack_size": "10 Ltr bucket", "mrp_paise": 640_000 }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let weather = v["id"].as_str().unwrap().to_string();
    if let Ok(dir) = std::env::var("VK_SCREENS_PHOTOS") {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        for (name, file) in [
            ("Asian Royale Emulsion 4L", "paint"),
            ("Asian Royale Emulsion 20L", "paint"),
            ("GI Bolt M8 x 50", "bolt"),
            ("CPVC Pipe 1 inch 3m", "pipe"),
            ("Brass Gate Valve 15mm", "valve"),
            ("Modular Switch 6A", "switch"),
            ("Vitrified Tile 600x600", "tile"),
        ] {
            let big = std::fs::read(format!("{dir}/{file}.jpg")).unwrap();
            let small = std::fs::read(format!("{dir}/{file}_t.jpg")).unwrap();
            let (st, v) = b
                .post(&format!("/products/{}/photos", pid(name)), &b.owner, json!({ "mime": "image/jpeg", "data": b64.encode(big), "thumb": b64.encode(small) }))
                .await;
            assert_eq!(st, StatusCode::OK, "{v}");
        }
    }
    let (_, sales_t) = b.member("meena", "Meena S", "salesperson").await;
    let product = pid("Asian Royale Emulsion 4L");

    // Phase 4b: Tally's prices brought in once, a Dealer list for Ganesh, its own price on one
    // product, a price rise starting next week, and a catalogue shared as a link.
    let (st, v) = b
        .post("/prices/from-tally", &b.owner, json!({ "confirm": true }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, lists) = b.get("/price-lists", &b.owner).await;
    let list_id = |name: &str| {
        lists["lists"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == name)
            .unwrap_or_else(|| panic!("{lists}"))["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let standard = list_id("Standard price (from Tally)");
    let dealer = list_id("Dealer");
    let version = lists["lists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == standard.as_str())
        .unwrap()["version"]
        .clone();
    let (st, v) = b.patch(&format!("/price-lists/{standard}"), &b.owner, json!({ "name": "Retail", "note": "Counter and walk-in customers", "version": version })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = b
        .post("/price-lists", &b.owner, json!({ "name": "Project (with GST)", "gst_mode": "with", "note": "Builders and contractors, quoted with GST" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let project = v["id"].as_str().unwrap().to_string();
    let (st, v) = b
        .post(
            &format!("/price-lists/{project}/prices"),
            &b.owner,
            json!({ "items": [
            { "product_id": pid("Vitrified Tile 600x600"), "price_paise": 27_500 },
            { "product_id": pid("CPVC Pipe 1 inch 3m"), "price_paise": 38_000 },
            { "product_id": pid("Asian Royale Emulsion 20L"), "price_paise": 980_000 },
        ], "reason": "Project rates for this quarter" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = b
        .post(
            &format!("/price-lists/{standard}/prices"),
            &b.owner,
            json!({ "items": [
            { "product_id": weather.clone(), "price_paise": 520_000 },
        ], "reason": "New product" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let next_week = vk_server::api::books::add_days(&today, 7).unwrap();
    let (st, v) = b
        .post(
            &format!("/price-lists/{standard}/prices"),
            &b.owner,
            json!({ "items": [
            { "product_id": pid("Asian Royale Emulsion 4L"), "price_paise": 185_000 },
            { "product_id": pid("Asian Royale Emulsion 20L"), "price_paise": 880_000 },
        ], "starts_on": next_week, "reason": "Asian Paints price rise" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = b
        .put(
            &format!("/parties/{gid}/price-list"),
            &b.owner,
            json!({ "list_id": dealer }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = b
        .post(&format!("/parties/{gid}/prices"), &b.owner, json!({ "product_id": pid("GI Bolt M8 x 50"), "price_paise": 850, "gst_mode": "before", "reason": "Yearly deal on bolts" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, share) = b
        .post("/catalogue-shares", &b.owner, json!({
            "title": "Asian Paints and plumbing", "note": "Rates before GST. Call 98450 12345 to order.",
            "product_ids": [pid("Asian Royale Emulsion 4L"), pid("Asian Royale Emulsion 20L"), weather.clone(), pid("CPVC Pipe 1 inch 3m"), pid("Brass Gate Valve 15mm"), pid("Vitrified Tile 600x600")],
            "price_mode": "list", "list_id": standard, "show_stock": true,
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{share}");
    let (st, v) = b
        .post("/catalogue-shares", &b.owner, json!({ "title": "Tiles for Hampi site", "product_ids": [pid("Vitrified Tile 600x600")], "price_mode": "none" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    b.patch(
        &format!("/catalogue-shares/{}", v["id"].as_str().unwrap()),
        &b.owner,
        json!({ "link_on": false }),
    )
    .await;

    let app = vk_server::api::router(b.h.state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:8480")
        .await
        .expect("port 8480 is free");
    let out = std::env::var("VK_SCREENS_OUT").unwrap_or_else(|_| "screens-env.json".into());
    std::fs::write(&out, json!({ "ws": b.ws, "owner": b.owner, "collector": ravi_t, "party": gid, "sales": sales_t, "product": product, "token": share["token"], "dealer": dealer, "retail": standard }).to_string()).unwrap();
    println!("serving on 127.0.0.1:8480, tokens in {out}");
    let serve = axum::serve(
        l,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    );
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1200), serve).await;
}
