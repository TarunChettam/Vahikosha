//! What the Tally connector (on the Tally PC) and the online server say to each other.
//!
//! The connector only ever calls the server, over HTTPS. Every request carries
//! `Authorization: Connector <connector id>.<secret>`; the server keeps only a hash of the secret.
//! Uploads are idempotent (rows are keyed by Tally's GUIDs), so a request that is retried
//! after a dropped connection changes nothing the second time.

use serde::{Deserialize, Serialize};

use crate::model::*;
use crate::request::MasterKind;

/// Most rows the connector sends in one upload request.
pub const MAX_ROWS: usize = 2000;
/// Most GUIDs in one "these still exist" request.
pub const MAX_GUIDS: usize = 50_000;

/// First contact: the Owner typed a one-time code from the web app into the connector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkRequest {
    pub code: String,
    /// The PC's name, shown in the web app ("Office PC").
    pub pc_name: String,
    pub version: String,
    pub os: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkReply {
    pub connector_id: String,
    /// Shown once; the connector keeps it protected on the PC (Windows DPAPI).
    pub secret: String,
    pub workspace_id: String,
    pub workspace_name: String,
}

/// A company that is open in Tally right now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenCompany {
    pub name: String,
    pub guid: String,
    pub books_from: Option<String>,
    pub last_voucher_date: Option<String>,
}

/// What the connector sees on its PC.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TallyState {
    /// Tally answered on its port.
    pub reachable: bool,
    /// "tally_prime", "tally_erp9" or "unknown".
    pub product: Option<String>,
    pub companies: Vec<OpenCompany>,
    pub error_code: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub version: String,
    pub os: String,
    pub pc_name: String,
    pub tally: TallyState,
}

/// What the server wants from the connector now.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Orders {
    /// The company chosen in the web app for this business (None = the Owner has not chosen yet).
    pub company: Option<ChosenCompany>,
    /// The server's position in the company's change counters.
    pub master_alter_id: i64,
    pub voucher_alter_id: i64,
    /// No sync has finished yet (everything must be read).
    pub never_synced: bool,
    /// Sync now: a quick sync is due or someone pressed "Sync now".
    pub sync_due: bool,
    /// Read everything and check for deletions.
    pub full_due: bool,
    /// Entries approved for "Push to Tally" are waiting.
    pub pushes_waiting: bool,
    /// Ask again after this many seconds (the wait call returns sooner when something changes).
    pub poll_s: u64,
    /// A newer connector is available.
    pub update: Option<UpdateOffer>,
    /// More businesses this PC should link itself to (the Owner ticked their Tally companies).
    /// Each carries a fresh one-time code for the normal link call on the same server.
    #[serde(default)]
    pub join: Vec<JoinOffer>,
    /// Every business this PC link feeds, each with its own orders (hello only). The connector
    /// goes through them one after another, naming the business on each call.
    #[serde(default)]
    pub businesses: Vec<BusinessOrders>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusinessOrders {
    pub workspace_id: String,
    pub workspace_name: String,
    pub orders: Orders,
}

/// The header that names the business a connector call is for (when one PC link feeds several).
pub const BUSINESS_HEADER: &str = "x-vahikosha-business";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinOffer {
    pub workspace_id: String,
    pub workspace_name: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChosenCompany {
    pub name: String,
    pub guid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateOffer {
    pub version: String,
    /// Where to download the new program (HTTPS).
    pub url: String,
    /// SHA-256 of the file, hex.
    pub sha256: String,
    /// Ed25519 signature over `vahikosha-connector-update-v1:<version>:<sha256>`, base64.
    /// The connector checks it against the release key built into it.
    pub signature: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    First,
    Quick,
    Full,
}

impl RunKind {
    pub fn code(self) -> &'static str {
        match self {
            RunKind::First => "first",
            RunKind::Quick => "quick",
            RunKind::Full => "full",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartRun {
    pub kind: RunKind,
    pub company: Company,
    pub product: String,
    /// Tally's counters went back (company restored from an older backup): everything is read again.
    pub restarted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunStarted {
    pub run_id: String,
}

/// One upload of masters or vouchers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "rows", rename_all = "snake_case")]
pub enum Rows {
    Groups(Vec<Group>),
    Ledgers(Vec<Ledger>),
    Units(Vec<Unit>),
    StockItems(Vec<StockItem>),
    /// Stock groups, godowns and voucher types.
    Plain(MasterKind, Vec<MasterHead>),
    Vouchers(Vec<Voucher>),
    /// Stock by godown and batch. A run that sends these finishes them with
    /// `Present::GodownStock`, which makes them replace the earlier figures.
    GodownStock(Vec<GodownStock>),
}

impl Rows {
    pub fn len(&self) -> usize {
        match self {
            Rows::Groups(v) => v.len(),
            Rows::Ledgers(v) => v.len(),
            Rows::Units(v) => v.len(),
            Rows::StockItems(v) => v.len(),
            Rows::Plain(_, v) => v.len(),
            Rows::Vouchers(v) => v.len(),
            Rows::GodownStock(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The counter this upload adds to in the run's counts.
    pub fn count_key(&self) -> &'static str {
        match self {
            Rows::Groups(_) => MasterKind::Group.key(),
            Rows::Ledgers(_) => MasterKind::Ledger.key(),
            Rows::Units(_) => MasterKind::Unit.key(),
            Rows::StockItems(_) => MasterKind::StockItem.key(),
            Rows::Plain(k, _) => k.key(),
            Rows::Vouchers(_) => "vouchers",
            Rows::GodownStock(_) => "godown_stock",
        }
    }
}

/// The deletion check: these GUIDs still exist in Tally. Anything else of that kind (or, for
/// vouchers, dated inside `from..=to`) is marked "deleted in Tally".
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum Present {
    Masters {
        kind: MasterKind,
        guids: Vec<String>,
    },
    Vouchers {
        from: String,
        to: String,
        guids: Vec<String>,
    },
    /// Godown stock was read again in this run. With no error, the rows sent in this run are the
    /// whole picture and replace the earlier ones. With an error (Tally could not give godown
    /// figures), the earlier figures are kept and the error is shown.
    GodownStock {
        #[serde(default)]
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Finish {
    Ok {
        master_alter_id: i64,
        voucher_alter_id: i64,
    },
    Failed {
        code: String,
        error: String,
    },
}

/// An entry the Owner or an Accountant pushed, for the connector to write into Tally.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushJob {
    pub id: String,
    /// The Tally import XML to send (an <ENVELOPE> with one voucher).
    pub xml: String,
    /// Sent before, with no answer recorded (the connection dropped): the connector must first
    /// look for the voucher by `remote_id` in Tally instead of sending it again.
    pub retry: bool,
    /// The voucher's REMOTEID in Tally, unique per entry, so a repeat can be recognised.
    pub remote_id: String,
    /// "voucher" (default) or "ledger" (a new party's ledger, created on a press only).
    #[serde(default = "voucher_kind")]
    pub kind: String,
    /// For a ledger: its exact name, to look it up in Tally before trying again.
    #[serde(default)]
    pub lookup_name: Option<String>,
}

fn voucher_kind() -> String {
    "voucher".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum PushResult {
    /// Tally created the voucher.
    Created {
        voucher_number: Option<String>,
        master_id: Option<i64>,
    },
    /// Tally refused it; nothing was written.
    Refused { error: String },
}
