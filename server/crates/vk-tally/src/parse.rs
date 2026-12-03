//! Tally replies -> model values. Accepts both TallyPrime and Tally.ERP 9 shapes.

use crate::model::*;
use crate::value::{amount, date, decimal, percent_bp, quantity, rate, yes};
use crate::xml::Node;

/// The records of a collection reply, by tag (for example "LEDGER").
pub fn records<'a>(root: &'a Node, tag: &'a str) -> Vec<&'a Node> {
    match root.find("COLLECTION") {
        Some(c) => c.all(tag).collect(),
        None => Vec::new(),
    }
}

/// A master's name: the NAME attribute, a NAME child, or the first name in its language list.
fn name_of(n: &Node) -> Option<String> {
    if let Some(a) = n.attr("NAME").map(str::trim).filter(|s| !s.is_empty()) {
        return Some(a.to_string());
    }
    if let Some(t) = n.text_of("NAME") {
        return Some(t.to_string());
    }
    n.child("LANGUAGENAME.LIST")
        .and_then(|l| l.child("NAME.LIST"))
        .and_then(|l| l.text_of("NAME"))
        .map(str::to_string)
}

/// A master's aliases: the names in its language list other than its own name, in order.
fn aliases_of(n: &Node, name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(l) = n.child("LANGUAGENAME.LIST").and_then(|l| l.child("NAME.LIST")) {
        for t in l.all("NAME").map(|x| x.text.trim()) {
            if !t.is_empty() && t != name.trim() && !out.iter().any(|o| o == t) {
                out.push(t.to_string());
            }
        }
    }
    out
}

fn text(n: &Node, tag: &str) -> Option<String> {
    n.text_of(tag).map(str::to_string)
}

fn int(n: &Node, tag: &str) -> i64 {
    n.text_of(tag)
        .and_then(|t| t.trim().parse::<i64>().ok())
        .unwrap_or(0)
}

fn money(n: &Node, tag: &str) -> i64 {
    n.text_of(tag).and_then(amount).unwrap_or(0)
}

fn qty(n: &Node, tag: &str) -> (i64, String) {
    n.text_of(tag)
        .and_then(quantity)
        .unwrap_or((0, String::new()))
}

/// Of several dated detail lists (HSN, GST, address...), the one that applies now.
fn latest<'a>(n: &'a Node, tag: &'a str) -> Option<&'a Node> {
    n.all(tag).max_by_key(|d| {
        d.text_of("APPLICABLEFROM")
            .and_then(date)
            .unwrap_or_default()
    })
}

fn head(n: &Node) -> MasterHead {
    MasterHead {
        guid: text(n, "GUID").unwrap_or_default(),
        name: name_of(n).unwrap_or_default(),
        parent: text(n, "PARENT"),
        master_id: int(n, "MASTERID"),
        alter_id: int(n, "ALTERID"),
    }
}

pub fn companies(root: &Node) -> Vec<Company> {
    records(root, "COMPANY")
        .into_iter()
        .filter_map(|n| {
            Some(Company {
                name: name_of(n)?,
                guid: text(n, "GUID").unwrap_or_default(),
                starting_from: n.text_of("STARTINGFROM").and_then(date),
                books_from: n.text_of("BOOKSFROM").and_then(date),
                alter_master_id: int(n, "ALTMSTID"),
                alter_voucher_id: int(n, "ALTVCHID"),
                last_voucher_date: n.text_of("LASTVOUCHERDATE").and_then(date),
            })
        })
        .collect()
}

pub fn heads(root: &Node, tag: &str) -> Vec<MasterHead> {
    records(root, tag)
        .into_iter()
        .map(head)
        .filter(|h| !h.guid.is_empty())
        .collect()
}

pub fn groups(root: &Node) -> Vec<Group> {
    records(root, "GROUP")
        .into_iter()
        .map(|n| Group {
            head: head(n),
            reserved_name: n
                .attr("RESERVEDNAME")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| text(n, "RESERVEDNAME")),
            is_revenue: yes(n.text_of("ISREVENUE")),
            is_deemed_positive: yes(n.text_of("ISDEEMEDPOSITIVE")),
        })
        .filter(|g| !g.head.guid.is_empty())
        .collect()
}

fn bill(n: &Node, amount_tag: &str) -> BillRef {
    BillRef {
        name: text(n, "NAME").unwrap_or_default(),
        kind: text(n, "BILLTYPE").unwrap_or_else(|| "New Ref".into()),
        amount: money(n, amount_tag),
        credit_period: text(n, "BILLCREDITPERIOD"),
        date: n.text_of("BILLDATE").and_then(date),
    }
}

fn address_lines(n: &Node) -> Option<String> {
    let list = n.child("ADDRESS.LIST")?;
    let lines: Vec<&str> = list
        .all("ADDRESS")
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join(", "))
}

pub fn ledgers(root: &Node) -> Vec<Ledger> {
    records(root, "LEDGER")
        .into_iter()
        .map(|n| {
            let gst = latest(n, "LEDGSTREGDETAILS.LIST");
            let mail = latest(n, "LEDMAILINGDETAILS.LIST");
            let head = head(n);
            Ledger {
                alias: aliases_of(n, &head.name).into_iter().next(),
                aliases: aliases_of(n, &head.name),
                head,
                gstin: gst
                    .and_then(|g| text(g, "GSTIN"))
                    .or_else(|| text(n, "PARTYGSTIN")),
                state: mail
                    .and_then(|m| text(m, "STATE"))
                    .or_else(|| text(n, "LEDSTATENAME")),
                address: mail.and_then(address_lines).or_else(|| address_lines(n)),
                pincode: mail
                    .and_then(|m| text(m, "PINCODE"))
                    .or_else(|| text(n, "PINCODE")),
                phone: text(n, "LEDGERPHONE"),
                mobile: text(n, "LEDGERMOBILE"),
                email: text(n, "EMAIL"),
                opening: money(n, "OPENINGBALANCE"),
                closing: money(n, "CLOSINGBALANCE"),
                is_billwise: yes(n.text_of("ISBILLWISEON")),
                credit_period: text(n, "BILLCREDITPERIOD"),
                opening_bills: n
                    .all("BILLALLOCATIONS.LIST")
                    .map(|b| bill(b, "OPENINGBALANCE"))
                    .filter(|b| !b.name.is_empty())
                    .collect(),
            }
        })
        .filter(|l| !l.head.guid.is_empty())
        .collect()
}

pub fn units(root: &Node) -> Vec<Unit> {
    records(root, "UNIT")
        .into_iter()
        .map(|n| Unit {
            head: head(n),
            is_simple: yes(n.text_of("ISSIMPLEUNIT")),
            decimal_places: int(n, "DECIMALPLACES"),
        })
        .filter(|u| !u.head.guid.is_empty())
        .collect()
}

/// The integrated GST rate from a GST details list: IGST if given, else CGST + SGST/UTGST.
fn gst_rate(details: &Node) -> Option<i32> {
    let mut integrated = None;
    let mut split = 0;
    let mut have_split = false;
    for sw in details.all("STATEWISEDETAILS.LIST") {
        for r in sw.all("RATEDETAILS.LIST") {
            let head = r
                .text_of("GSTRATEDUTYHEAD")
                .unwrap_or("")
                .to_ascii_lowercase();
            let Some(bp) = r.text_of("GSTRATE").and_then(percent_bp) else {
                continue;
            };
            if head.contains("igst") || head.contains("integrated") {
                integrated = integrated.or(Some(bp));
            } else if head.contains("cgst")
                || head.contains("sgst")
                || head.contains("utgst")
                || head.contains("central")
                || head.contains("state")
            {
                split += bp;
                have_split = true;
            }
        }
        if integrated.is_some() {
            break;
        }
    }
    integrated.or(have_split.then_some(split))
}

pub fn stock_items(root: &Node) -> Vec<StockItem> {
    records(root, "STOCKITEM")
        .into_iter()
        .map(|n| {
            let gst = latest(n, "GSTDETAILS.LIST");
            let hsn = latest(n, "HSNDETAILS.LIST")
                .and_then(|h| text(h, "HSNCODE"))
                .or_else(|| gst.and_then(|g| text(g, "HSNCODE")));
            let (opening_qty, _) = qty(n, "OPENINGBALANCE");
            let (closing_qty, _) = qty(n, "CLOSINGBALANCE");
            StockItem {
                head: head(n),
                unit: text(n, "BASEUNITS"),
                hsn,
                gst_rate_bp: gst.and_then(gst_rate),
                opening_qty,
                opening_value: money(n, "OPENINGVALUE"),
                closing_qty,
                closing_value: money(n, "CLOSINGVALUE"),
                prices: item_prices(n),
            }
        })
        .filter(|s| !s.head.guid.is_empty())
        .collect()
}

/// Tally's standard selling prices and price-level prices of one stock item.
///
/// ```xml
/// <STANDARDPRICELIST.LIST><DATE>20260401</DATE><RATE>120.00/Nos</RATE></STANDARDPRICELIST.LIST>
/// <FULLPRICELIST.LIST><DATE>20260401</DATE><PRICELEVEL>Wholesale</PRICELEVEL>
///   <PRICELEVELLIST.LIST><DATE>20260401</DATE><RATE>100.00/Nos</RATE><DISCOUNT>2</DISCOUNT>
///     <STARTINGFROM> 10 Nos</STARTINGFROM><ENDINGAT> 50 Nos</ENDINGAT></PRICELEVELLIST.LIST>
/// </FULLPRICELIST.LIST>
/// ```
pub fn item_prices(n: &Node) -> Vec<ItemPrice> {
    let mut out = Vec::new();
    for sp in n.all("STANDARDPRICELIST.LIST") {
        if let Some((rate, unit)) = sp.text_of("RATE").and_then(rate).filter(|(r, _)| *r != 0) {
            out.push(ItemPrice { level: None, date: date_field(sp, "DATE"), rate: rate.abs(), unit, from_qty: 0, discount_bp: None });
        }
    }
    for fp in n.all("FULLPRICELIST.LIST") {
        let Some(level) = fp.text_of("PRICELEVEL").map(str::trim).filter(|l| !l.is_empty()) else { continue };
        let outer_date = date_field(fp, "DATE");
        for pl in fp.all("PRICELEVELLIST.LIST") {
            let Some((rate, unit)) = pl.text_of("RATE").and_then(rate).filter(|(r, _)| *r != 0) else { continue };
            out.push(ItemPrice {
                level: Some(level.to_string()),
                date: date_field(pl, "DATE").or_else(|| outer_date.clone()),
                rate: rate.abs(),
                unit,
                from_qty: pl.text_of("STARTINGFROM").and_then(quantity).map(|(q, _)| q.max(0)).unwrap_or(0),
                discount_bp: pl.text_of("DISCOUNT").and_then(percent_bp).filter(|d| *d != 0),
            });
        }
    }
    out
}

/// A date field that may carry the date as text or in a `P` attribute ("1-Jan-2026").
fn date_field(n: &Node, tag: &str) -> Option<String> {
    let c = n.child(tag)?;
    Some(c.text.trim())
        .filter(|t| !t.is_empty())
        .and_then(date)
        .or_else(|| c.attr("P").and_then(date))
}

/// The batches of one godown (a reply to `request::godown_batches`). Rows with nothing in
/// stock are dropped. Tally's "Primary Batch" (batches not kept) becomes `batch: None`.
pub fn godown_batches(root: &Node, godown: &str) -> Vec<GodownStock> {
    records(root, "BATCH")
        .into_iter()
        .filter_map(|n| {
            let item = text(n, "STOCKITEMNAME").or_else(|| text(n, "PARENT"))?;
            let (closing_qty, _) = qty(n, "CLOSINGBALANCE");
            let closing_value = money(n, "CLOSINGVALUE");
            if closing_qty == 0 && closing_value == 0 {
                return None;
            }
            let batch = name_of(n).filter(|b| {
                let l = b.to_ascii_lowercase();
                l != "primary batch" && !l.is_empty()
            });
            Some(GodownStock {
                item,
                godown: text(n, "GODOWNNAME").unwrap_or_else(|| godown.to_string()),
                batch,
                closing_qty,
                closing_value,
                expiry: date_field(n, "EXPIRYPERIOD"),
                made_on: date_field(n, "MFDON"),
            })
        })
        .collect()
}

fn ledger_line(n: &Node) -> Option<LedgerLine> {
    Some(LedgerLine {
        ledger: text(n, "LEDGERNAME")?,
        amount: money(n, "AMOUNT"),
        bills: n
            .all("BILLALLOCATIONS.LIST")
            .map(|b| bill(b, "AMOUNT"))
            .filter(|b| !b.name.is_empty() || b.kind != "New Ref")
            .collect(),
    })
}

fn item_line(n: &Node) -> Option<ItemLine> {
    let item = text(n, "STOCKITEMNAME")?;
    let (q, unit) = n
        .text_of("BILLEDQTY")
        .or(n.text_of("ACTUALQTY"))
        .and_then(quantity)
        .unwrap_or((0, String::new()));
    let r = n.text_of("RATE").and_then(rate);
    Some(ItemLine {
        item,
        qty: q,
        unit: if unit.is_empty() {
            r.as_ref().map(|(_, u)| u.clone()).unwrap_or_default()
        } else {
            unit
        },
        rate: r.map(|(p, _)| p),
        amount: money(n, "AMOUNT"),
        discount_bp: n
            .text_of("DISCOUNT")
            .and_then(|d| decimal(d, 2))
            .and_then(|v| i32::try_from(v).ok())
            .filter(|v| *v != 0),
        godown: n
            .child("BATCHALLOCATIONS.LIST")
            .and_then(|b| text(b, "GODOWNNAME")),
    })
}

pub fn voucher(n: &Node) -> Option<Voucher> {
    let guid = text(n, "GUID")?;
    let all_ledger: Vec<&Node> = n.all("ALLLEDGERENTRIES.LIST").collect();
    let all_inv: Vec<&Node> = n.all("ALLINVENTORYENTRIES.LIST").collect();
    let inventory: Vec<&Node> = if all_inv.is_empty() {
        n.all("INVENTORYENTRIES.LIST").collect()
    } else {
        all_inv
    };
    // ALLLEDGERENTRIES holds every posting. Without it (invoice view), the party and tax lines
    // are in LEDGERENTRIES and each item's sales or purchase ledger is in its allocations.
    let ledger_lines: Vec<LedgerLine> = if all_ledger.is_empty() {
        n.all("LEDGERENTRIES.LIST")
            .filter_map(ledger_line)
            .chain(
                inventory
                    .iter()
                    .flat_map(|i| i.all("ACCOUNTINGALLOCATIONS.LIST").filter_map(ledger_line)),
            )
            .collect()
    } else {
        all_ledger.into_iter().filter_map(ledger_line).collect()
    };
    Some(Voucher {
        guid,
        master_id: int(n, "MASTERID"),
        alter_id: int(n, "ALTERID"),
        date: n.text_of("DATE").and_then(date).unwrap_or_default(),
        voucher_type: text(n, "VOUCHERTYPENAME")
            .or_else(|| n.attr("VCHTYPE").map(str::to_string))
            .unwrap_or_default(),
        number: text(n, "VOUCHERNUMBER"),
        party: text(n, "PARTYLEDGERNAME"),
        narration: text(n, "NARRATION"),
        reference: text(n, "REFERENCE"),
        is_cancelled: yes(n.text_of("ISCANCELLED")),
        is_optional: yes(n.text_of("ISOPTIONAL")),
        ledger_lines,
        item_lines: inventory.into_iter().filter_map(item_line).collect(),
    })
}

pub fn vouchers(root: &Node) -> Vec<Voucher> {
    records(root, "VOUCHER")
        .into_iter()
        .filter_map(voucher)
        .collect()
}

pub fn voucher_ids(root: &Node) -> Vec<VoucherId> {
    records(root, "VOUCHER")
        .into_iter()
        .filter_map(|n| {
            Some(VoucherId {
                guid: text(n, "GUID")?,
                alter_id: int(n, "ALTERID"),
            })
        })
        .collect()
}

/// An error Tally put inside an otherwise normal reply, if any.
pub fn reply_error(root: &Node) -> Option<String> {
    if let Some(e) = root.find("LINEERROR") {
        return Some(e.text.trim().to_string());
    }
    if let Some(r) = root.child("RESPONSE") {
        let t = r.text.trim();
        if t.to_ascii_lowercase().contains("unknown request") || t.contains("error") {
            return Some(t.to_string());
        }
    }
    None
}
