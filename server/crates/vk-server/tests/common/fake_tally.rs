//! A stand-in for TallyPrime or Tally.ERP 9 on a local port, built from an in-memory company.
//! It answers the same export requests Vahikosha sends, honours the alter-ID filter and date
//! range, and replies in the chosen product's shape. Tests change the company between syncs.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::routing::get;

#[derive(Clone, Copy, PartialEq)]
pub enum Flavor {
    Prime,
    Erp9,
}

#[derive(Clone)]
pub struct Master {
    pub tag: &'static str,
    pub guid: String,
    pub name: String,
    pub parent: String,
    pub master_id: i64,
    pub alter_id: i64,
    pub closing: String,
    /// Ledgers: opening balance as Tally writes it ("-5000.00" is debit); empty for none.
    pub opening: String,
    pub gstin: Option<String>,
    pub opening_bill: Option<(String, String, String)>,
    /// Stock items: closing quantity as Tally writes it (" 10 Nos" when unset).
    pub qty: Option<String>,
    /// Stock items: more XML inside the item, as Tally writes it (price lists, GST details).
    pub extra: String,
    /// Ledgers: the alias (second name), as Tally keeps it in LANGUAGENAME.LIST.
    pub alias: Option<String>,
    /// Ledgers: any further aliases (third name on).
    pub more_aliases: Vec<String>,
    pub deleted: bool,
}

/// Stock of one item and batch in one godown ("Batch : Godown" rows).
#[derive(Clone)]
pub struct Batch {
    pub item: String,
    pub godown: String,
    pub batch: String,
    pub qty: String,
    pub value: String,
    pub expiry: Option<String>,
}

#[derive(Clone)]
pub struct Line {
    pub ledger: String,
    pub amount: String,
    pub bill: Option<(String, String)>,
    /// Bill allocations that came in through an import: (name, type, amount).
    pub bills: Vec<(String, String, String)>,
}

#[derive(Clone)]
pub struct Item {
    pub item: String,
    pub qty: String,
    pub rate: String,
    pub amount: String,
    pub sales_ledger: String,
}

#[derive(Clone)]
pub struct Vch {
    pub guid: String,
    pub master_id: i64,
    pub alter_id: i64,
    pub date: String,
    pub vtype: String,
    pub number: String,
    pub party: Option<String>,
    pub lines: Vec<Line>,
    pub items: Vec<Item>,
    pub deleted: bool,
    /// Set on vouchers that came in through an import ("Push to Tally").
    pub remote_id: Option<String>,
}

pub struct Model {
    pub flavor: Flavor,
    pub company: String,
    pub company_guid: String,
    pub books_from: String,
    pub alter: i64,
    pub next_id: i64,
    pub masters: Vec<Master>,
    pub vouchers: Vec<Vch>,
    pub requests: Vec<String>,
    pub down: bool,
    /// Save an imported voucher but lose the answer (the connection drops).
    pub lose_import_reply: bool,
    pub batches: Vec<Batch>,
    /// Answer godown batch requests with an error, like a Tally that cannot give them.
    pub batch_error: bool,
}

impl Model {
    pub fn bump(&mut self) -> i64 {
        self.alter += 1;
        self.alter
    }

    pub fn add_master(&mut self, tag: &'static str, name: &str, parent: &str) -> &mut Master {
        let alter = self.bump();
        self.next_id += 1;
        self.masters.push(Master {
            tag,
            guid: format!("g-{tag}-{}", self.next_id),
            name: name.into(),
            parent: parent.into(),
            master_id: self.next_id,
            alter_id: alter,
            closing: String::new(),
            opening: String::new(),
            gstin: None,
            opening_bill: None,
            qty: None,
            extra: String::new(),
            alias: None,
            more_aliases: Vec::new(),
            deleted: false,
        });
        self.masters.last_mut().unwrap()
    }

    pub fn master(&mut self, name: &str) -> &mut Master {
        self.masters
            .iter_mut()
            .find(|m| m.name == name)
            .expect("master")
    }

    /// Rename like Tally: the master's alter ID rises, vouchers show the new name, but their
    /// own alter IDs do not change.
    pub fn rename(&mut self, old: &str, new: &str) {
        let a = self.bump();
        let m = self.master(old);
        m.name = new.into();
        m.alter_id = a;
        for v in &mut self.vouchers {
            if v.party.as_deref() == Some(old) {
                v.party = Some(new.into());
            }
            for l in &mut v.lines {
                if l.ledger == old {
                    l.ledger = new.into();
                }
            }
        }
    }

    pub fn add_voucher(
        &mut self,
        date: &str,
        vtype: &str,
        number: &str,
        party: Option<&str>,
        lines: Vec<Line>,
        items: Vec<Item>,
    ) -> String {
        let a = self.bump();
        self.next_id += 1;
        let guid = format!("v-{}", self.next_id);
        self.vouchers.push(Vch {
            guid: guid.clone(),
            master_id: self.next_id,
            alter_id: a,
            date: date.into(),
            vtype: vtype.into(),
            number: number.into(),
            party: party.map(Into::into),
            lines,
            items,
            deleted: false,
            remote_id: None,
        });
        guid
    }

    pub fn voucher(&mut self, guid: &str) -> &mut Vch {
        let a = self.bump();
        let v = self
            .vouchers
            .iter_mut()
            .find(|v| v.guid == guid)
            .expect("voucher");
        v.alter_id = a;
        v
    }

    /// Deleting in Tally raises the company's counter but leaves nothing to fetch.
    pub fn delete_voucher(&mut self, guid: &str) {
        self.bump();
        self.vouchers
            .iter_mut()
            .find(|v| v.guid == guid)
            .expect("voucher")
            .deleted = true;
    }

    fn alt_mst(&self) -> i64 {
        self.masters
            .iter()
            .map(|m| m.alter_id)
            .max()
            .unwrap_or(0)
            .max(if self.masters.is_empty() { 0 } else { 1 })
    }
    fn alt_vch(&self) -> i64 {
        self.vouchers.iter().map(|v| v.alter_id).max().unwrap_or(0)
    }
}

pub fn line(ledger: &str, amount: &str, bill: Option<(&str, &str)>) -> Line {
    Line {
        ledger: ledger.into(),
        amount: amount.into(),
        bill: bill.map(|(a, b)| (a.into(), b.into())),
        bills: vec![],
    }
}

#[derive(Clone)]
pub struct FakeTally {
    pub model: Arc<Mutex<Model>>,
    pub port: u16,
}

impl FakeTally {
    pub async fn start(flavor: Flavor) -> FakeTally {
        Self::start_on(flavor, "127.0.0.1:0").await
    }

    pub async fn start_on(flavor: Flavor, addr: &str) -> FakeTally {
        let model = Arc::new(Mutex::new(Model {
            flavor,
            company: "Demo Traders".into(),
            company_guid: "co-guid-1".into(),
            books_from: "2024-04-01".into(),
            alter: 0,
            next_id: 0,
            masters: Vec::new(),
            vouchers: Vec::new(),
            requests: Vec::new(),
            down: false,
            lose_import_reply: false,
            batches: Vec::new(),
            batch_error: false,
        }));
        let app = Router::new()
            .route("/", get(ping).post(export))
            .with_state(model.clone());
        let l = tokio::net::TcpListener::bind(addr).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        FakeTally { model, port }
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut Model) -> T) -> T {
        f(&mut self.model.lock().unwrap())
    }

    pub fn take_requests(&self) -> Vec<String> {
        std::mem::take(&mut self.model.lock().unwrap().requests)
    }
}

async fn ping(State(m): State<Arc<Mutex<Model>>>) -> Result<String, axum::http::StatusCode> {
    let m = m.lock().unwrap();
    if m.down {
        return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(match m.flavor {
        Flavor::Prime => "<RESPONSE>TallyPrime Server is Running</RESPONSE>".into(),
        Flavor::Erp9 => "<RESPONSE>Tally.ERP 9 Server is Running</RESPONSE>".into(),
    })
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = s.find(a)? + a.len();
    let j = s[i..].find(b)? + i;
    Some(&s[i..j])
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// "1-Apr-2024" -> "2024-04-01"
fn iso(d: &str) -> String {
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let p: Vec<&str> = d.split('-').collect();
    let m = M.iter().position(|x| *x == p[1]).unwrap() + 1;
    format!("{}-{:02}-{:02}", p[2], m, p[0].parse::<u32>().unwrap())
}

fn compact(d: &str) -> String {
    d.replace('-', "")
}

async fn export(
    State(m): State<Arc<Mutex<Model>>>,
    body: Bytes,
) -> Result<String, axum::http::StatusCode> {
    let req = vk_tally::xml::decode(&body);
    let mut m = m.lock().unwrap();
    if m.down {
        return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
    }
    m.requests.push(req.clone());
    // Vahikosha sends imports in Tally's classic shape ("Import Data"), as real Tally accepts.
    if req.contains("<TALLYREQUEST>Import Data</TALLYREQUEST>") {
        return import(&mut m, &req);
    }
    let id = between(&req, "<ID>", "</ID>").unwrap_or("").to_string();
    let after: i64 = between(&req, "$ALTERID &gt; ", "<")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(-1);
    if let Some(c) = between(&req, "<SVCURRENTCOMPANY>", "</SVCURRENTCOMPANY>")
        && c.replace("&amp;", "&") != m.company
    {
        return Ok(format!(
            "<ENVELOPE><BODY><DATA><LINEERROR>Could not set 'SVCurrentCompany' to '{c}'</LINEERROR></DATA></BODY></ENVELOPE>"
        ));
    }
    let mut out = String::from(
        "<ENVELOPE><HEADER><VERSION>1</VERSION><STATUS>1</STATUS></HEADER><BODY><DESC></DESC><DATA><COLLECTION>",
    );
    let tag_for = |id: &str| -> Option<&'static str> {
        Some(match id.trim_start_matches("Vk").trim_end_matches("Ids") {
            "Group" => "GROUP",
            "Ledger" => "LEDGER",
            "Unit" => "UNIT",
            "StockGroup" => "STOCKGROUP",
            "StockItem" => "STOCKITEM",
            "Godown" => "GODOWN",
            "VoucherType" => "VOUCHERTYPE",
            _ => return None,
        })
    };
    if id == "VkLedgerByName" {
        let want = between(&req, "$Name = \"", "\"").unwrap_or("").replace("&amp;", "&");
        for x in m.masters.iter().filter(|x| x.tag == "LEDGER" && !x.deleted && x.name == want) {
            out.push_str(&format!("<LEDGER NAME=\"{}\"><GUID>{}</GUID><MASTERID> {}</MASTERID></LEDGER>", esc(&x.name), x.guid, x.master_id));
        }
    } else if id == "VkByRemoteId" {
        let want = between(&req, "$RemoteID = \"", "\"")
            .unwrap_or("")
            .to_string();
        for v in m
            .vouchers
            .iter()
            .filter(|v| !v.deleted && v.remote_id.as_deref() == Some(want.as_str()))
        {
            out.push_str(&format!(
                "<VOUCHER REMOTEID=\"{}\"><MASTERID> {}</MASTERID><VOUCHERNUMBER>{}</VOUCHERNUMBER></VOUCHER>",
                esc(&want), v.master_id, esc(&v.number)
            ));
        }
    } else if id == "VkGodownBatches" {
        if m.batch_error {
            return Ok("<ENVELOPE><BODY><DATA><LINEERROR>Unknown type 'Batch : Godown'</LINEERROR></DATA></BODY></ENVELOPE>".into());
        }
        let godown = between(&req, "<CHILDOF>", "</CHILDOF>").unwrap_or("").replace("&amp;", "&");
        for b in m.batches.iter().filter(|b| b.godown == godown) {
            out.push_str(&format!(
                "<BATCH NAME=\"{}\"><PARENT TYPE=\"String\">{}</PARENT><GODOWNNAME TYPE=\"String\">{}</GODOWNNAME><CLOSINGBALANCE TYPE=\"Quantity\"> {}</CLOSINGBALANCE><CLOSINGVALUE TYPE=\"Amount\">{}</CLOSINGVALUE>{}</BATCH>",
                esc(&b.batch), esc(&b.item), esc(&b.godown), b.qty, debit(&b.value),
                b.expiry.as_deref().map(|e| format!("<EXPIRYPERIOD JD=\"1\" P=\"{e}\" TYPE=\"Due Date\">{e}</EXPIRYPERIOD>")).unwrap_or_default()
            ));
        }
    } else if id == "VkCompanies" {
        out.push_str(&format!(
            "<COMPANY NAME=\"{}\"><GUID>{}</GUID><STARTINGFROM>{}</STARTINGFROM><BOOKSFROM>{}</BOOKSFROM><ALTMSTID> {}</ALTMSTID><ALTVCHID> {}</ALTVCHID></COMPANY>",
            esc(&m.company), m.company_guid, compact(&m.books_from), compact(&m.books_from), m.alt_mst(), m.alt_vch()
        ));
    } else if id == "VkVouchers" || id == "VkVoucherIds" {
        let from = iso(between(&req, "<SVFROMDATE TYPE=\"Date\">", "<").unwrap());
        let to = iso(between(&req, "<SVTODATE TYPE=\"Date\">", "<").unwrap());
        let only_ids = id == "VkVoucherIds";
        for v in m
            .vouchers
            .iter()
            .filter(|v| !v.deleted && v.alter_id > after && v.date >= from && v.date <= to)
        {
            out.push_str(&voucher_xml(v, m.flavor, only_ids));
        }
    } else if let Some(tag) = tag_for(&id) {
        for x in m
            .masters
            .iter()
            .filter(|x| x.tag == tag && !x.deleted && x.alter_id > after)
        {
            out.push_str(&master_xml(x, m.flavor));
        }
    } else {
        return Ok("<RESPONSE>Unknown Request, cannot be processed</RESPONSE>".into());
    }
    out.push_str("</COLLECTION></DATA></BODY></ENVELOPE>");
    Ok(out)
}

/// An import of one voucher, checked like Tally: every ledger must exist.
fn import(m: &mut Model, req: &str) -> Result<String, axum::http::StatusCode> {
    let unesc = |s: &str| {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&amp;", "&")
    };
    // The names after the first in the language list are the aliases; Tally takes the list whole.
    let aliases_in = |req: &str| -> Vec<String> {
        between(req, "<NAME.LIST", "</NAME.LIST>")
            .map(|list| list.split("<NAME>").skip(2).filter_map(|x| x.split('<').next()).map(unesc).collect())
            .unwrap_or_default()
    };
    if req.contains("<REPORTNAME>All Masters</REPORTNAME>") && req.contains("ACTION=\"Alter\"") {
        let name = unesc(between(req, "<LEDGER NAME=\"", "\"").unwrap_or_default());
        let mut aliases = aliases_in(req).into_iter();
        let Some(i) = m.masters.iter().position(|x| x.tag == "LEDGER" && x.name == name && !x.deleted) else {
            return Ok(format!("<RESPONSE><CREATED>0</CREATED><ALTERED>0</ALTERED><ERRORS>1</ERRORS><LINEERROR>Ledger '{}' does not exist!</LINEERROR></RESPONSE>", esc(&name)));
        };
        let alter = m.bump();
        let x = &mut m.masters[i];
        x.alias = aliases.next();
        x.more_aliases = aliases.collect();
        x.alter_id = alter;
        return Ok("<RESPONSE><CREATED>0</CREATED><ALTERED>1</ALTERED><DELETED>0</DELETED><ERRORS>0</ERRORS></RESPONSE>".into());
    }
    if req.contains("<REPORTNAME>All Masters</REPORTNAME>") {
        let name = unesc(between(req, "<NAME>", "<").unwrap_or_default());
        let parent = unesc(between(req, "<PARENT>", "<").unwrap_or_default());
        if m.masters.iter().any(|x| x.tag == "LEDGER" && x.name == name && !x.deleted) {
            return Ok(format!(
                "<RESPONSE><CREATED>0</CREATED><ALTERED>0</ALTERED><ERRORS>1</ERRORS><LINEERROR>Ledger '{}' already exists!</LINEERROR></RESPONSE>",
                esc(&name)
            ));
        }
        if !m.masters.iter().any(|x| x.tag == "GROUP" && x.name == parent && !x.deleted) {
            return Ok(format!(
                "<RESPONSE><CREATED>0</CREATED><ALTERED>0</ALTERED><ERRORS>1</ERRORS><LINEERROR>Group '{}' does not exist!</LINEERROR></RESPONSE>",
                esc(&parent)
            ));
        }
        let gstin = between(req, "<PARTYGSTIN>", "<").map(unesc);
        let mut aliases = aliases_in(req).into_iter();
        let x = m.add_master("LEDGER", &name, &parent);
        x.gstin = gstin;
        x.alias = aliases.next();
        x.more_aliases = aliases.collect();
        let id = x.master_id;
        if m.lose_import_reply {
            return Err(axum::http::StatusCode::BAD_GATEWAY);
        }
        return Ok(format!("<RESPONSE><CREATED>1</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><LASTMID>{id}</LASTMID><ERRORS>0</ERRORS></RESPONSE>"));
    }
    let remote = between(req, "REMOTEID=\"", "\"").map(unesc);
    let party = between(req, "<PARTYLEDGERNAME>", "<").map(unesc);
    let vtype = between(req, "<VOUCHERTYPENAME>", "<")
        .map(unesc)
        .unwrap_or_default();
    let d = between(req, "<DATE>", "<").unwrap_or("20260101");
    let date = format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8]);
    let mut lines = Vec::new();
    let mut rest = req;
    while let Some(i) = rest.find("<ALLLEDGERENTRIES.LIST>") {
        let chunk = &rest[i..];
        let end = chunk.find("</ALLLEDGERENTRIES.LIST>").unwrap();
        let body = &chunk[..end];
        let ledger = unesc(between(body, "<LEDGERNAME>", "<").unwrap());
        let amount = between(body, "<AMOUNT>", "<").unwrap().to_string();
        if !m
            .masters
            .iter()
            .any(|x| x.tag == "LEDGER" && x.name == ledger && !x.deleted)
        {
            return Ok(format!(
                "<RESPONSE><CREATED>0</CREATED><ALTERED>0</ALTERED><ERRORS>1</ERRORS><LINEERROR>Ledger '{}' does not exist!</LINEERROR></RESPONSE>",
                esc(&ledger)
            ));
        }
        let mut l = line(&ledger, &amount, None);
        let mut b = body;
        while let Some(j) = b.find("<BILLALLOCATIONS.LIST>") {
            let c = &b[j..];
            let e = c.find("</BILLALLOCATIONS.LIST>").unwrap();
            let one = &c[..e];
            l.bills.push((
                unesc(between(one, "<NAME>", "<").unwrap_or_default()),
                between(one, "<BILLTYPE>", "<").unwrap_or_default().to_string(),
                between(one, "<AMOUNT>", "<").unwrap_or_default().to_string(),
            ));
            b = &c[e..];
        }
        lines.push(l);
        rest = &chunk[end..];
    }
    let n = m.vouchers.len() + 1;
    let guid = m.add_voucher(&date, &vtype, &format!("P-{n}"), party.as_deref(), lines, vec![]);
    let v = m.vouchers.iter_mut().find(|v| v.guid == guid).unwrap();
    v.remote_id = remote;
    let master_id = v.master_id;
    if m.lose_import_reply {
        return Err(axum::http::StatusCode::BAD_GATEWAY);
    }
    Ok(format!(
        "<RESPONSE><CREATED>1</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><LASTVCHID>{master_id}</LASTVCHID><ERRORS>0</ERRORS></RESPONSE>"
    ))
}

fn master_xml(x: &Master, flavor: Flavor) -> String {
    let mut s = format!(
        "<{t} NAME=\"{n}\" RESERVEDNAME=\"\"><GUID TYPE=\"String\">{g}</GUID><PARENT TYPE=\"String\">{p}</PARENT><MASTERID TYPE=\"Number\"> {mi}</MASTERID><ALTERID TYPE=\"Number\"> {ai}</ALTERID>",
        t = x.tag,
        n = esc(&x.name),
        g = x.guid,
        p = esc(&x.parent),
        mi = x.master_id,
        ai = x.alter_id
    );
    match x.tag {
        "LEDGER" => {
            if let Some(a) = &x.alias {
                let more: String = x.more_aliases.iter().map(|m| format!("<NAME>{}</NAME>", esc(m))).collect();
                s.push_str(&format!("<LANGUAGENAME.LIST><NAME.LIST TYPE=\"String\"><NAME>{}</NAME><NAME>{}</NAME>{more}</NAME.LIST></LANGUAGENAME.LIST>", esc(&x.name), esc(a)));
            }
            if !x.opening.is_empty() {
                s.push_str(&format!("<OPENINGBALANCE TYPE=\"Amount\">{}</OPENINGBALANCE>", x.opening));
            }
            s.push_str(&format!("<CLOSINGBALANCE TYPE=\"Amount\">{}</CLOSINGBALANCE><ISBILLWISEON TYPE=\"Logical\">Yes</ISBILLWISEON>", x.closing));
            if let Some(g) = &x.gstin {
                match flavor {
                    Flavor::Prime => s.push_str(&format!(
                        "<LEDGSTREGDETAILS.LIST><APPLICABLEFROM TYPE=\"Date\">20170701</APPLICABLEFROM><GSTIN TYPE=\"String\">{g}</GSTIN></LEDGSTREGDETAILS.LIST><LEDMAILINGDETAILS.LIST><APPLICABLEFROM TYPE=\"Date\">20170701</APPLICABLEFROM><STATE TYPE=\"String\">Karnataka</STATE></LEDMAILINGDETAILS.LIST>"
                    )),
                    Flavor::Erp9 => s.push_str(&format!("<PARTYGSTIN TYPE=\"String\">{g}</PARTYGSTIN><LEDSTATENAME TYPE=\"String\">Karnataka</LEDSTATENAME>")),
                }
            }
            if let Some((name, date, amount)) = &x.opening_bill {
                s.push_str(&format!(
                    "<BILLALLOCATIONS.LIST><NAME TYPE=\"String\">{}</NAME><BILLDATE TYPE=\"Date\">{}</BILLDATE><OPENINGBALANCE TYPE=\"Amount\">{}</OPENINGBALANCE><BILLCREDITPERIOD>30 Days</BILLCREDITPERIOD></BILLALLOCATIONS.LIST>",
                    esc(name), compact(date), amount
                ));
            }
        }
        "STOCKITEM" => {
            let qty = x.qty.as_deref().unwrap_or(" 10 Nos");
            s.push_str(&format!(
                "<BASEUNITS TYPE=\"String\">{}</BASEUNITS><CLOSINGBALANCE TYPE=\"Quantity\">{}</CLOSINGBALANCE><CLOSINGVALUE TYPE=\"Amount\">{}</CLOSINGVALUE>",
                esc(qty.split_whitespace().nth(1).unwrap_or("Nos")),
                qty,
                debit(&x.closing)
            ));
            s.push_str(&x.extra);
        }
        _ => {}
    }
    s.push_str(&format!("</{}>", x.tag));
    s
}

fn voucher_xml(v: &Vch, flavor: Flavor, only_ids: bool) -> String {
    let mut s = format!(
        "<VOUCHER VCHTYPE=\"{}\" ACTION=\"Create\"><GUID TYPE=\"String\">{}</GUID><ALTERID TYPE=\"Number\"> {}</ALTERID>",
        esc(&v.vtype),
        v.guid,
        v.alter_id
    );
    if only_ids {
        s.push_str("</VOUCHER>");
        return s;
    }
    s.push_str(&format!(
        "<DATE TYPE=\"Date\">{}</DATE><VOUCHERTYPENAME>{}</VOUCHERTYPENAME><VOUCHERNUMBER>{}</VOUCHERNUMBER><MASTERID> {}</MASTERID><ISCANCELLED>No</ISCANCELLED><ISOPTIONAL>No</ISOPTIONAL>",
        compact(&v.date), esc(&v.vtype), esc(&v.number), v.master_id
    ));
    if let Some(p) = &v.party {
        s.push_str(&format!("<PARTYLEDGERNAME>{}</PARTYLEDGERNAME>", esc(p)));
    }
    let line_xml = |tag: &str, l: &Line| {
        let mut x = format!(
            "<{tag}><LEDGERNAME>{}</LEDGERNAME><AMOUNT>{}</AMOUNT>",
            esc(&l.ledger),
            l.amount
        );
        if let Some((b, k)) = &l.bill {
            x.push_str(&format!(
                "<BILLALLOCATIONS.LIST><NAME>{}</NAME><BILLTYPE>{}</BILLTYPE><BILLCREDITPERIOD>30 Days</BILLCREDITPERIOD><AMOUNT>{}</AMOUNT></BILLALLOCATIONS.LIST>",
                esc(b), k, l.amount
            ));
        }
        for (b, k, a) in &l.bills {
            x.push_str(&format!(
                "<BILLALLOCATIONS.LIST><NAME>{}</NAME><BILLTYPE>{}</BILLTYPE><AMOUNT>{}</AMOUNT></BILLALLOCATIONS.LIST>",
                esc(b), k, a
            ));
        }
        x.push_str(&format!("</{tag}>"));
        x
    };
    let invoice_view = flavor == Flavor::Erp9 && !v.items.is_empty();
    if invoice_view {
        // Tally.ERP 9 invoice view: party and tax lines here, sales ledger inside each item.
        for l in &v.lines {
            if !v.items.iter().any(|i| i.sales_ledger == l.ledger) {
                s.push_str(&line_xml("LEDGERENTRIES.LIST", l));
            }
        }
        for i in &v.items {
            s.push_str(&format!(
                "<INVENTORYENTRIES.LIST><STOCKITEMNAME>{}</STOCKITEMNAME><RATE>{}</RATE><AMOUNT>{}</AMOUNT><BILLEDQTY> {}</BILLEDQTY><ACCOUNTINGALLOCATIONS.LIST><LEDGERNAME>{}</LEDGERNAME><AMOUNT>{}</AMOUNT></ACCOUNTINGALLOCATIONS.LIST></INVENTORYENTRIES.LIST>",
                esc(&i.item), i.rate, i.amount, i.qty, esc(&i.sales_ledger), i.amount
            ));
        }
    } else {
        for l in &v.lines {
            s.push_str(&line_xml("ALLLEDGERENTRIES.LIST", l));
        }
        for i in &v.items {
            s.push_str(&format!(
                "<ALLINVENTORYENTRIES.LIST><STOCKITEMNAME>{}</STOCKITEMNAME><RATE>{}</RATE><AMOUNT>{}</AMOUNT><BILLEDQTY> {}</BILLEDQTY></ALLINVENTORYENTRIES.LIST>",
                esc(&i.item), i.rate, i.amount, i.qty
            ));
        }
    }
    s.push_str("</VOUCHER>");
    s
}

/// Tally writes the value of stock held as a debit: "51840.00" in a test is "-51840.00" on the wire.
fn debit(v: &str) -> String {
    match v.trim().strip_prefix('-') {
        Some(rest) => rest.to_string(),
        None => format!("-{}", v.trim()),
    }
}
