//! The only way Vahikosha writes to Tally: "Push to Tally".
//!
//! Entries are stored in Vahikosha first. Only when the Owner or an Accountant presses
//! "Push to Tally" does the server build an import request here, and the Tally connector send it.
//! Every voucher carries a REMOTEID unique to the entry, so if the answer is lost after Tally
//! saved the voucher, the connector finds it by REMOTEID instead of sending it a second time.

use serde::{Deserialize, Serialize};

use crate::xml::{Node, escape};

/// One ledger line. `amount` in paise with Tally's sign: negative = debit, positive = credit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftLine {
    pub ledger: String,
    pub amount: i64,
    /// Bill-wise details for a party line: which bills it settles. Same sign as `amount`.
    /// Whatever the bills do not cover goes "On Account".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bills: Vec<DraftBill>,
}

/// One bill a party line settles ("Agst Ref") or opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftBill {
    pub name: String,
    pub amount: i64,
}

/// An accounting voucher to create in Tally (Journal, Receipt, Payment, Contra...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoucherDraft {
    /// "YYYY-MM-DD"
    pub date: String,
    pub voucher_type: String,
    pub number: Option<String>,
    pub narration: Option<String>,
    pub party: Option<String>,
    pub lines: Vec<DraftLine>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum DraftError {
    #[error("a voucher needs at least two lines")]
    TooFewLines,
    #[error("debits and credits must be equal (they differ by {0} paise)")]
    NotBalanced(i64),
    #[error("every line needs a ledger and an amount")]
    EmptyLine,
    #[error("the date must be YYYY-MM-DD")]
    BadDate,
    #[error("the bills on a line cannot add up to more than the line")]
    BillsTooLarge,
}

impl VoucherDraft {
    pub fn check(&self) -> Result<(), DraftError> {
        if self.lines.len() < 2 {
            return Err(DraftError::TooFewLines);
        }
        if self
            .lines
            .iter()
            .any(|l| l.ledger.trim().is_empty() || l.amount == 0)
        {
            return Err(DraftError::EmptyLine);
        }
        let sum: i64 = self.lines.iter().map(|l| l.amount).sum();
        if sum != 0 {
            return Err(DraftError::NotBalanced(sum));
        }
        for l in &self.lines {
            let total: i64 = l.bills.iter().map(|b| b.amount).sum();
            if l.bills.iter().any(|b| b.name.trim().is_empty() || b.amount == 0 || b.amount.signum() != l.amount.signum())
                || total.abs() > l.amount.abs()
            {
                return Err(DraftError::BillsTooLarge);
            }
        }
        let b = self.date.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return Err(DraftError::BadDate);
        }
        Ok(())
    }
}

fn rupees(paise: i64) -> String {
    let sign = if paise < 0 { "-" } else { "" };
    let p = paise.unsigned_abs();
    format!("{sign}{}.{:02}", p / 100, p % 100)
}

/// The import request for one voucher.
pub fn voucher_import(
    company: &str,
    d: &VoucherDraft,
    remote_id: &str,
) -> Result<String, DraftError> {
    d.check()?;
    // Tally's import wants YYYYMMDD.
    let date = iso_compact(&d.date).ok_or(DraftError::BadDate)?;
    let mut v = format!(
        "<VOUCHER REMOTEID=\"{}\" VCHTYPE=\"{}\" ACTION=\"Create\" OBJVIEW=\"Accounting Voucher View\">\
<DATE>{date}</DATE><VOUCHERTYPENAME>{}</VOUCHERTYPENAME>",
        escape(remote_id),
        escape(&d.voucher_type),
        escape(&d.voucher_type)
    );
    if let Some(n) = &d.number {
        v.push_str(&format!("<VOUCHERNUMBER>{}</VOUCHERNUMBER>", escape(n)));
    }
    if let Some(p) = &d.party {
        v.push_str(&format!("<PARTYLEDGERNAME>{}</PARTYLEDGERNAME>", escape(p)));
    }
    if let Some(n) = &d.narration {
        v.push_str(&format!("<NARRATION>{}</NARRATION>", escape(n)));
    }
    for l in &d.lines {
        v.push_str(&format!(
            "<ALLLEDGERENTRIES.LIST><LEDGERNAME>{}</LEDGERNAME><ISDEEMEDPOSITIVE>{}</ISDEEMEDPOSITIVE>{}<AMOUNT>{}</AMOUNT>",
            escape(&l.ledger),
            if l.amount < 0 { "Yes" } else { "No" },
            if d.party.as_deref() == Some(l.ledger.as_str()) { "<ISPARTYLEDGER>Yes</ISPARTYLEDGER>" } else { "" },
            rupees(l.amount)
        ));
        // The party line always carries bill-wise details: the bills it settles, and the rest
        // "On Account", so a bill-wise ledger never gets an entry without them.
        let is_party = d.party.as_deref() == Some(l.ledger.as_str());
        if !l.bills.is_empty() || is_party {
            let mut left = l.amount;
            for b in &l.bills {
                left -= b.amount;
                v.push_str(&format!(
                    "<BILLALLOCATIONS.LIST><NAME>{}</NAME><BILLTYPE>Agst Ref</BILLTYPE><AMOUNT>{}</AMOUNT></BILLALLOCATIONS.LIST>",
                    escape(&b.name),
                    rupees(b.amount)
                ));
            }
            if left != 0 {
                v.push_str(&format!(
                    "<BILLALLOCATIONS.LIST><NAME>{}</NAME><BILLTYPE>On Account</BILLTYPE><AMOUNT>{}</AMOUNT></BILLALLOCATIONS.LIST>",
                    escape(remote_id),
                    rupees(left)
                ));
            }
        }
        v.push_str("</ALLLEDGERENTRIES.LIST>");
    }
    v.push_str("</VOUCHER>");
    Ok(import("Vouchers", company, &v))
}

/// A party ledger to create in Tally (a party first made in Vahikosha), on a press only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerDraft {
    pub name: String,
    /// "Sundry Debtors" or "Sundry Creditors" (or a group under them).
    pub parent: String,
    pub gstin: Option<String>,
    pub state: Option<String>,
    pub address: Option<String>,
    pub pincode: Option<String>,
    pub mobile: Option<String>,
    pub email: Option<String>,
    pub credit_days: Option<i64>,
    /// The party code, written as the ledger's alias.
    #[serde(default)]
    pub alias: Option<String>,
}

/// The ledger's names: its name first, then its aliases, in the shape Tally keeps them (the
/// same shape the Chittam Windows app has used with real Tally to set aliases).
fn names(name: &str, aliases: &[&str]) -> String {
    let mut x = format!("<NAME>{}</NAME>", escape(name.trim()));
    let mut seen: Vec<&str> = vec![name.trim()];
    for a in aliases.iter().map(|a| a.trim()) {
        if !a.is_empty() && !seen.contains(&a) {
            x.push_str(&format!("<NAME>{}</NAME>", escape(a)));
            seen.push(a);
        }
    }
    format!("<LANGUAGENAME.LIST><NAME.LIST TYPE=\"String\">{x}</NAME.LIST><LANGUAGEID> 1033</LANGUAGEID></LANGUAGENAME.LIST>")
}

/// An import request in Tally's classic shape ("Import Data"), which both TallyPrime and
/// Tally.ERP 9 accept.
fn import(report: &str, company: &str, message: &str) -> String {
    format!(
        "<ENVELOPE><HEADER><TALLYREQUEST>Import Data</TALLYREQUEST></HEADER><BODY><IMPORTDATA><REQUESTDESC>\
<REPORTNAME>{report}</REPORTNAME><STATICVARIABLES><SVCURRENTCOMPANY>{}</SVCURRENTCOMPANY></STATICVARIABLES></REQUESTDESC>\
<REQUESTDATA><TALLYMESSAGE xmlns:UDF=\"TallyUDF\">{message}</TALLYMESSAGE></REQUESTDATA></IMPORTDATA></BODY></ENVELOPE>",
        escape(company)
    )
}

/// The import request that sets an existing ledger's party code (on a press only). Tally takes
/// the language list whole, so it is sent whole: the new code first, then the ledger's other
/// aliases (`keep`), so aliases typed in Tally stay. The old code is simply left out of `keep`.
pub fn ledger_alias_alter(company: &str, name: &str, code: &str, keep: &[String]) -> String {
    let mut list: Vec<&str> = vec![code];
    list.extend(keep.iter().map(String::as_str));
    import(
        "All Masters",
        company,
        &format!(
            "<LEDGER NAME=\"{}\" ACTION=\"Alter\">{}</LEDGER>",
            escape(name.trim()),
            names(name, &list)
        ),
    )
}

/// The import request that creates one ledger. Bill-wise details are switched on, so receipts
/// and payments can settle bills from the first entry.
pub fn ledger_import(company: &str, l: &LedgerDraft) -> String {
    let opt = |tag: &str, v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("<{tag}>{}</{tag}>", escape(s)))
            .unwrap_or_default()
    };
    let address = l
        .address
        .as_deref()
        .map(|a| {
            let lines: String = a
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("<ADDRESS>{}</ADDRESS>", escape(s)))
                .collect();
            if lines.is_empty() { String::new() } else { format!("<ADDRESS.LIST TYPE=\"String\">{lines}</ADDRESS.LIST>") }
        })
        .unwrap_or_default();
    let gst = match l.gstin.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(g) => format!("<GSTREGISTRATIONTYPE>Regular</GSTREGISTRATIONTYPE><PARTYGSTIN>{}</PARTYGSTIN>", escape(g)),
        None => "<GSTREGISTRATIONTYPE>Unregistered/Consumer</GSTREGISTRATIONTYPE>".into(),
    };
    let credit = l
        .credit_days
        .filter(|d| *d > 0)
        .map(|d| format!("<BILLCREDITPERIOD>{d} Days</BILLCREDITPERIOD>"))
        .unwrap_or_default();
    let alias: Vec<&str> = l.alias.as_deref().into_iter().collect();
    let message = format!(
        "<LEDGER NAME=\"{name}\" ACTION=\"Create\">{names}\
<PARENT>{parent}</PARENT><ISBILLWISEON>Yes</ISBILLWISEON>{credit}{address}{state}{pincode}{mobile}{email}{gst}</LEDGER>",
        name = escape(l.name.trim()),
        names = names(&l.name, &alias),
        parent = escape(&l.parent),
        state = opt("LEDSTATENAME", &l.state),
        pincode = opt("PINCODE", &l.pincode),
        mobile = opt("LEDGERMOBILE", &l.mobile),
        email = opt("EMAIL", &l.email),
    );
    import("All Masters", company, &message)
}

/// Look for a ledger by its exact name (did an earlier "create ledger" already reach Tally?).
pub fn find_ledger_by_name(company: &str, name: &str) -> String {
    format!(
        "<ENVELOPE><HEADER><VERSION>1</VERSION><TALLYREQUEST>Export</TALLYREQUEST><TYPE>Collection</TYPE><ID>VkLedgerByName</ID></HEADER>\
<BODY><DESC><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT><SVCURRENTCOMPANY>{}</SVCURRENTCOMPANY></STATICVARIABLES>\
<TDL><TDLMESSAGE><COLLECTION NAME=\"VkLedgerByName\" ISMODIFY=\"No\"><TYPE>Ledger</TYPE><FETCH>GUID, MASTERID</FETCH>\
<FILTER>VkName</FILTER></COLLECTION><SYSTEM TYPE=\"Formulae\" NAME=\"VkName\">$Name = \"{}\"</SYSTEM></TDLMESSAGE></TDL></DESC></BODY></ENVELOPE>",
        escape(company),
        escape(&name.replace('"', ""))
    )
}

/// Tally's refusal, said plainly, with what to do about it.
pub fn explain_error(raw: &str) -> String {
    let r = raw.to_lowercase();
    let quoted = raw
        .split('\'')
        .nth(1)
        .map(str::to_string)
        .unwrap_or_default();
    if r.contains("ledger") && r.contains("does not exist") {
        return format!(
            "Tally has no ledger named \"{quoted}\". Check the spelling of the party, cash, bank or expense ledger, or create it in Tally, then push again."
        );
    }
    if r.contains("voucher type") && r.contains("does not exist") {
        return format!(
            "Tally has no voucher type named \"{quoted}\". Change the voucher type in Vahikosha's money settings, then push again."
        );
    }
    if r.contains("already exists") {
        return "Tally already has a ledger with this name. Link the party to that ledger instead of creating a new one.".into();
    }
    if r.contains("date") && (r.contains("out of range") || r.contains("before") || r.contains("beyond") || r.contains("not within")) {
        return "The date is outside the period of the books open in Tally. Change the entry's date, or open the right financial year in Tally.".into();
    }
    if r.contains("locked") || r.contains("security") || r.contains("not allowed") {
        return "Tally did not allow this entry (the period or the voucher type may be locked, or the Tally user lacks rights).".into();
    }
    if r.contains("could not set") && r.contains("svcurrentcompany") {
        return "The company is not open in Tally. Open it on the Tally PC; the entry will go through then.".into();
    }
    format!("Tally refused the entry: {raw}")
}

fn iso_compact(iso: &str) -> Option<String> {
    let b = iso.as_bytes();
    (b.len() == 10 && b[4] == b'-' && b[7] == b'-')
        .then(|| format!("{}{}{}", &iso[0..4], &iso[5..7], &iso[8..10]))
}

/// What Tally said about an import.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportResult {
    pub created: i64,
    pub altered: i64,
    pub errors: i64,
    pub last_voucher_id: Option<i64>,
    pub error_text: Option<String>,
}

pub fn import_result(root: &Node) -> ImportResult {
    let num = |tag: &str| {
        root.find(tag)
            .and_then(|n| n.text.trim().parse::<i64>().ok())
            .unwrap_or(0)
    };
    let error_text = root
        .find("LINEERROR")
        .map(|n| n.text.trim().to_string())
        .filter(|s| !s.is_empty());
    ImportResult {
        created: num("CREATED"),
        altered: num("ALTERED"),
        errors: num("ERRORS") + num("EXCEPTIONS"),
        last_voucher_id: root
            .find("LASTVCHID")
            .and_then(|n| n.text.trim().parse().ok())
            .filter(|v: &i64| *v > 0),
        error_text,
    }
}

/// Look for a voucher by its REMOTEID (did an earlier push already reach Tally?).
pub fn find_by_remote_id(company: &str, remote_id: &str) -> String {
    format!(
        "<ENVELOPE><HEADER><VERSION>1</VERSION><TALLYREQUEST>Export</TALLYREQUEST><TYPE>Collection</TYPE><ID>VkByRemoteId</ID></HEADER>\
<BODY><DESC><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT><SVCURRENTCOMPANY>{}</SVCURRENTCOMPANY></STATICVARIABLES>\
<TDL><TDLMESSAGE><COLLECTION NAME=\"VkByRemoteId\" ISMODIFY=\"No\"><TYPE>Voucher</TYPE><FETCH>MASTERID, VOUCHERNUMBER, REMOTEID</FETCH>\
<FILTER>VkRemote</FILTER></COLLECTION><SYSTEM TYPE=\"Formulae\" NAME=\"VkRemote\">$RemoteID = \"{}\"</SYSTEM></TDLMESSAGE></TDL></DESC></BODY></ENVELOPE>",
        escape(company),
        escape(&remote_id.replace('"', ""))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> VoucherDraft {
        VoucherDraft {
            date: "2026-12-01".into(),
            voucher_type: "Receipt".into(),
            number: None,
            narration: Some("Cash from A & B".into()),
            party: Some("A & B Traders".into()),
            lines: vec![
                DraftLine {
                    ledger: "Cash".into(),
                    amount: -150_050,
                    bills: vec![],
                },
                DraftLine {
                    ledger: "A & B Traders".into(),
                    amount: 150_050,
                    bills: vec![DraftBill {
                        name: "S-1".into(),
                        amount: 100_000,
                    }],
                },
            ],
        }
    }

    #[test]
    fn builds_a_balanced_voucher_with_its_remote_id() {
        let x = voucher_import("My Co", &draft(), "vk-123").unwrap();
        assert!(x.contains("<TALLYREQUEST>Import Data</TALLYREQUEST>") && x.contains("<REPORTNAME>Vouchers</REPORTNAME>"));
        assert!(x.contains("REMOTEID=\"vk-123\""));
        assert!(x.contains("<DATE>20261201</DATE>"));
        assert!(x.contains("<AMOUNT>-1500.50</AMOUNT>"));
        assert!(x.contains("<ISDEEMEDPOSITIVE>Yes</ISDEEMEDPOSITIVE>"));
        assert!(x.contains("A &amp; B Traders"));
        assert!(x.contains("<ISPARTYLEDGER>Yes</ISPARTYLEDGER>"));
        assert!(x.contains("<NAME>S-1</NAME><BILLTYPE>Agst Ref</BILLTYPE><AMOUNT>1000.00</AMOUNT>"));
        // The rest of the line goes on account.
        assert!(x.contains("<BILLTYPE>On Account</BILLTYPE><AMOUNT>500.50</AMOUNT>"));
    }

    #[test]
    fn bills_cannot_exceed_their_line() {
        let mut d = draft();
        d.lines[1].bills[0].amount = 200_000;
        assert_eq!(d.check(), Err(DraftError::BillsTooLarge));
        d.lines[1].bills[0].amount = -100;
        assert_eq!(d.check(), Err(DraftError::BillsTooLarge));
    }

    #[test]
    fn builds_a_ledger_with_bill_wise_details() {
        let x = ledger_import(
            "My Co",
            &LedgerDraft {
                name: "New & Co".into(),
                parent: "Sundry Debtors".into(),
                gstin: Some("29ABCDE1234F1Z5".into()),
                state: Some("Karnataka".into()),
                address: Some("1 Main Road\nMysuru".into()),
                pincode: None,
                mobile: Some("9800000000".into()),
                email: None,
                credit_days: Some(30),
                alias: Some("R1-MYSURU-001".into()),
            },
        );
        assert!(x.contains("<REPORTNAME>All Masters</REPORTNAME>"));
        assert!(x.contains("<NAME.LIST TYPE=\"String\"><NAME>New &amp; Co</NAME><NAME>R1-MYSURU-001</NAME></NAME.LIST><LANGUAGEID> 1033</LANGUAGEID>"), "{x}");
        // A new code: the ledger's other aliases stay, the old code is left out by the caller.
        let a = ledger_alias_alter("My Co", "New & Co", "R1-MYSURU-002", &["NEWCO".into(), "New & Co".into()]);
        assert!(a.contains("<LEDGER NAME=\"New &amp; Co\" ACTION=\"Alter\">"), "{a}");
        assert!(a.contains("<NAME>New &amp; Co</NAME><NAME>R1-MYSURU-002</NAME><NAME>NEWCO</NAME></NAME.LIST>"), "{a}");
        assert!(x.contains("<LEDGER NAME=\"New &amp; Co\" ACTION=\"Create\">"));
        assert!(x.contains("<ISBILLWISEON>Yes</ISBILLWISEON>"));
        assert!(x.contains("<ADDRESS>Mysuru</ADDRESS>"));
        assert!(x.contains("<PARTYGSTIN>29ABCDE1234F1Z5</PARTYGSTIN>"));
        assert!(x.contains("<BILLCREDITPERIOD>30 Days</BILLCREDITPERIOD>"));
    }

    #[test]
    fn explains_common_refusals() {
        assert!(explain_error("Ledger 'Cash Box' does not exist!").contains("no ledger named \"Cash Box\""));
        assert!(explain_error("Voucher Type 'Rcpt' does not exist!").contains("money settings"));
        assert!(explain_error("Something odd").contains("Something odd"));
    }

    #[test]
    fn refuses_unbalanced_or_thin_vouchers() {
        let mut d = draft();
        d.lines[1].amount = 100;
        assert!(matches!(d.check(), Err(DraftError::NotBalanced(_))));
        d.lines.pop();
        assert_eq!(d.check(), Err(DraftError::TooFewLines));
    }

    #[test]
    fn reads_tallys_answer() {
        let root = crate::xml::parse_str(
            "<RESPONSE><CREATED>1</CREATED><ALTERED>0</ALTERED><ERRORS>0</ERRORS><LASTVCHID>812</LASTVCHID></RESPONSE>",
        )
        .unwrap();
        let r = import_result(&root);
        assert_eq!((r.created, r.errors, r.last_voucher_id), (1, 0, Some(812)));
        let root = crate::xml::parse_str(
            "<RESPONSE><CREATED>0</CREATED><ERRORS>1</ERRORS><LINEERROR>Ledger 'X' does not exist!</LINEERROR></RESPONSE>",
        )
        .unwrap();
        let r = import_result(&root);
        assert_eq!(r.errors, 1);
        assert_eq!(r.error_text.as_deref(), Some("Ledger 'X' does not exist!"));
    }
}
