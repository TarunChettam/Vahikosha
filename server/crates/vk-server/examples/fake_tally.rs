//! A stand-in Tally with a small made-up company, for trying the Tally screens without Tally.
//!
//!   cargo run -p vk-server --example fake_tally -- [prime|erp9] [port]
//!
//! It listens on 127.0.0.1 (port 9000 unless given) and answers like TallyPrime or Tally.ERP 9.
//! Every name, GSTIN and amount in it is invented.

#[allow(dead_code)]
#[path = "../tests/common/fake_tally.rs"]
mod fake_tally;

use fake_tally::{FakeTally, Flavor, Item, line};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flavor = if args.first().map(String::as_str) == Some("erp9") {
        Flavor::Erp9
    } else {
        Flavor::Prime
    };
    let port = args
        .get(1)
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(9000);
    let t = FakeTally::start_on(flavor, &format!("127.0.0.1:{port}")).await;
    t.with(|m| {
        m.company = "Demo Electricals".into();
        for (g, p) in [
            ("Sundry Debtors", "&#4; Primary"),
            ("Sundry Creditors", "&#4; Primary"),
            ("Sales Accounts", "&#4; Primary"),
            ("Purchase Accounts", "&#4; Primary"),
            ("Cash-in-Hand", "&#4; Primary"),
            ("Bank Accounts", "&#4; Primary"),
            ("Duties & Taxes", "&#4; Primary"),
            ("Bengaluru Retail", "Sundry Debtors"),
        ] {
            m.add_master("GROUP", g, p);
        }
        for u in ["Nos", "Box", "Mtr"] {
            m.add_master("UNIT", u, "");
        }
        m.add_master("GODOWN", "Main Location", "");
        for v in ["Sales", "Purchase", "Receipt", "Payment", "Journal"] {
            m.add_master("VOUCHERTYPE", v, "");
        }
        for g in ["Fans", "Wires", "Switches"] {
            m.add_master("STOCKGROUP", g, "");
        }
        for (name, group, closing) in [
            ("Ceiling Fan 1200mm", "Fans", "-1,84,500.00"),
            ("Pedestal Fan", "Fans", "-42,300.00"),
            ("Copper Wire 1.5 sq mm", "Wires", "-2,16,750.00"),
            ("Copper Wire 2.5 sq mm", "Wires", "-1,08,900.00"),
            ("Modular Switch 6A", "Switches", "-38,640.00"),
            ("Modular Socket 16A", "Switches", "-27,180.00"),
        ] {
            m.add_master("STOCKITEM", name, group).closing = closing.into();
        }
        let parties = [
            (
                "Sri Ganesh Agencies",
                "Sundry Debtors",
                "-1,18,450.50",
                Some("29ABCDE1234F1Z5"),
            ),
            (
                "Lakshmi Electric Stores",
                "Bengaluru Retail",
                "-64,900.00",
                Some("29PQRSX5678K1Z2"),
            ),
            ("Mahadeva Traders", "Sundry Debtors", "-23,600.00", None),
            (
                "Sunrise Cables Pvt Ltd",
                "Sundry Creditors",
                "2,45,000.00",
                Some("33LMNOP4321Q1Z9"),
            ),
            (
                "Kaveri Switchgear",
                "Sundry Creditors",
                "86,400.00",
                Some("29WXYZA8765B1Z3"),
            ),
        ];
        for (name, group, closing, gstin) in parties {
            let l = m.add_master("LEDGER", name, group);
            l.closing = closing.into();
            l.gstin = gstin.map(Into::into);
        }
        m.master("Mahadeva Traders").opening_bill = Some((
            "OB/24-25/7".into(),
            "2024-03-12".into(),
            "-23,600.00".into(),
        ));
        for (name, group) in [
            ("Sales", "Sales Accounts"),
            ("Purchase", "Purchase Accounts"),
            ("Cash", "Cash-in-Hand"),
            ("Canara Bank", "Bank Accounts"),
        ] {
            m.add_master("LEDGER", name, group);
        }
        let fan = |q: i64| Item {
            item: "Ceiling Fan 1200mm".into(),
            qty: format!("{q} Nos"),
            rate: "2,450.00/Nos".into(),
            amount: format!("{}.00", q * 2450),
            sales_ledger: "Sales".into(),
        };
        m.add_voucher(
            "2024-10-03",
            "Sales",
            "S/24-25/101",
            Some("Sri Ganesh Agencies"),
            vec![
                line(
                    "Sri Ganesh Agencies",
                    "-1,22,500.00",
                    Some(("S/24-25/101", "New Ref")),
                ),
                line("Sales", "1,22,500.00", None),
            ],
            vec![fan(50)],
        );
        m.add_voucher(
            "2024-11-15",
            "Sales",
            "S/24-25/134",
            Some("Lakshmi Electric Stores"),
            vec![
                line(
                    "Lakshmi Electric Stores",
                    "-64,900.00",
                    Some(("S/24-25/134", "New Ref")),
                ),
                line("Sales", "64,900.00", None),
            ],
            vec![],
        );
        m.add_voucher(
            "2024-11-20",
            "Receipt",
            "R/24-25/88",
            Some("Sri Ganesh Agencies"),
            vec![
                line(
                    "Sri Ganesh Agencies",
                    "4,049.50",
                    Some(("S/24-25/101", "Agst Ref")),
                ),
                line("Canara Bank", "-4,049.50", None),
            ],
            vec![],
        );
        m.add_voucher(
            "2024-11-22",
            "Purchase",
            "SC/1187",
            Some("Sunrise Cables Pvt Ltd"),
            vec![
                line(
                    "Sunrise Cables Pvt Ltd",
                    "2,45,000.00",
                    Some(("SC/1187", "New Ref")),
                ),
                line("Purchase", "-2,45,000.00", None),
            ],
            vec![],
        );
    });
    println!(
        "Stand-in Tally ({}) for \"Demo Electricals\" on http://127.0.0.1:{port}. Press Ctrl+C to stop.",
        if flavor == Flavor::Prime {
            "TallyPrime"
        } else {
            "Tally.ERP 9"
        }
    );
    tokio::signal::ctrl_c().await.ok();
}
