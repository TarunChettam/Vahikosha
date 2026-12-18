//! Local API, version 1. Every route lives under /api/v1.

pub mod attachments;
mod auth_routes;
pub mod backups;
pub mod books;
pub mod catalogue;
pub mod companies;
pub mod share;
pub mod connector;
pub mod dispatch;
mod devices;
pub mod followups;
mod members;
pub mod parties;
pub mod products;
pub mod prices;
pub mod money;
pub mod purchases;
pub mod push;
pub mod receivables;
pub mod routes;
pub mod sales;
pub mod setup;
pub mod tally;
pub mod tally_companies;
mod workspaces;

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::{get, patch, post, put};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use crate::error::{ApiError, ApiResult};
use crate::perms::ROLE_TEMPLATES;
use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    let ws = Router::new()
        .route(
            "/",
            get(workspaces::get_workspace).patch(workspaces::update_workspace),
        )
        .route(
            "/branches",
            get(workspaces::list_branches).post(workspaces::create_branch),
        )
        .route(
            "/members",
            get(members::list_members).post(members::add_member),
        )
        .route("/members/{member_id}", patch(members::update_member))
        .route("/members/{member_id}/{action}", post(members::member_action))
        .route("/roles", get(members::list_roles))
        .route("/permission-catalogue", get(members::permission_catalogue))
        .route(
            "/roles/{role_id}/permissions",
            put(members::set_role_permissions),
        )
        .route("/me/permissions", get(members::my_permissions))
        .route(
            "/me/defaults",
            get(members::get_defaults).put(members::put_defaults),
        )
        .route("/audit", get(workspaces::list_audit))
        .route(
            "/backups",
            get(backups::list_backups).post(backups::create_backup),
        )
        .route(
            "/support-access",
            post(workspaces::grant_support).get(workspaces::list_support),
        )
        .route(
            "/support-access/{grant_id}/revoke",
            post(workspaces::revoke_support),
        )
        .route("/devices", get(devices::list_devices))
        .route("/devices/pairing-codes", post(devices::create_pairing_code))
        .route("/devices/this-device", get(devices::this_device))
        .route(
            "/devices/attachments/{attachment_id}/{action}",
            post(devices::attachment_action),
        )
        .route("/devices/{device_id}/history", get(devices::device_history))
        .route("/tally", get(tally::get_status))
        .route("/tally/settings", put(tally::put_settings))
        .route("/tally/sync", post(tally::sync_now))
        .route(
            "/tally/companies",
            get(tally_companies::list).post(tally_companies::sync_picked),
        )
        .route("/tally/runs", get(tally::list_runs))
        .route("/tally/summary", get(tally::summary))
        .route("/tally/ledgers", get(tally::list_ledgers))
        .route("/tally/stock-items", get(tally::list_stock_items))
        .route("/tally/vouchers", get(tally::list_vouchers))
        .route("/tally/vouchers/{guid}", get(tally::get_voucher))
        .route("/tally/outstanding", get(tally::list_outstanding))
        .route(
            "/tally/connector",
            get(connector::get_connector).delete(connector::unlink_connector),
        )
        .route("/tally/connector/code", post(connector::create_link_code))
        .route("/tally/connector/download", get(connector::get_download))
        .route(
            "/tally/pushes",
            get(push::list_pushes).post(push::create_push),
        )
        .route("/tally/push", put(push::put_push_setting))
        .route("/tally/pushes/{id}/cancel", post(push::cancel_push))
        .route("/money/settings", get(money::get_settings).put(money::put_settings))
        .route("/money/entries", get(money::list_entries).post(money::create_entry))
        .route("/money/entries/{id}", get(money::get_entry).patch(money::update_entry))
        .route("/money/entries/{id}/push", post(money::push_entry))
        .route(
            "/money/entries/{id}/attachments",
            post(money::add_attachment).layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route("/money/entries/{id}/{action}", post(money::entry_action))
        .route("/money/attachments/{id}", get(money::get_attachment))
        .route("/money/cash", get(money::cash_held))
        .route("/money/handovers", post(money::create_handover))
        .route("/money/offline-pack", get(money::offline_pack))
        .route("/parties", get(parties::list_parties).post(parties::create_party))
        .route("/parties/{id}", get(parties::get_party).patch(parties::update_party))
        .route("/parties/in-companies", post(parties::create_in_companies))
        .route("/parties/{id}/push-ledger", get(parties::push_ledger_preview).post(parties::push_ledger))
        .route("/party-code", get(parties::suggest_code))
        .route("/parties/{id}/contacts", post(parties::add_contact))
        .route("/parties/{id}/contacts/{cid}", patch(parties::update_contact))
        .route("/parties/{id}/bills", get(parties::party_bills))
        .route("/parties/{id}/ledger", get(parties::party_ledger))
        .route("/parties/{id}/activity", get(parties::party_activity))
        .route("/party-lists", get(parties::list_lists))
        .route("/party-groups", post(parties::create_group))
        .route("/territories", post(parties::create_territory))
        .route("/search", get(parties::search))
        .route("/follow-ups", get(followups::list).post(followups::create))
        .route("/follow-ups/{id}/close", post(followups::close))
        .route("/receivables", get(receivables::list))
        .route("/dashboard", get(receivables::dashboard))
        .route("/products", get(products::list_products).post(products::create_product))
        .route("/products/{id}", get(products::get_product).patch(products::update_product))
        .route("/products/{id}/movements", get(products::product_movements))
        .route(
            "/products/{id}/photos",
            post(products::add_image).layer(DefaultBodyLimit::max(6 * 1024 * 1024)),
        )
        .route("/products/{id}/photos/{iid}/{action}", post(products::image_action))
        .route("/product-photos/{iid}", get(products::get_image))
        .route("/product-lists", get(products::product_lists))
        .route("/product-categories", post(products::create_category))
        .route("/stock/alerts", get(products::stock_alerts))
        .route("/products/{id}/prices", get(prices::product_prices))
        .route("/price-lists", get(prices::list_price_lists).post(prices::create_price_list))
        .route("/price-lists/{id}", patch(prices::update_price_list))
        .route("/price-lists/{id}/prices", get(prices::list_prices).post(prices::set_prices))
        .route("/price-lists/{id}/export", get(prices::export_list))
        .route(
            "/price-lists/{id}/import",
            post(prices::import_list).layer(DefaultBodyLimit::max(12 * 1024 * 1024)),
        )
        .route("/prices/from-tally", post(prices::bring_in_from_tally))
        .route("/price-check", get(prices::price_check))
        .route("/parties/{id}/pricing", get(prices::party_pricing))
        .route("/parties/{id}/price-list", put(prices::set_party_list))
        .route("/parties/{id}/prices", post(prices::set_party_price))
        .route("/parties/{id}/products", get(prices::party_products))
        .route("/party-groups/{id}/price-list", put(prices::set_group_list))
        .route("/catalogue/offline-pack", get(catalogue::offline_pack))
        .route("/catalogue-shares", get(catalogue::list_shares).post(catalogue::create_share))
        .route("/catalogue-shares/{id}", patch(catalogue::update_share))
        .route("/catalogue-shares/{id}/pdf", get(catalogue::share_pdf))
        .route("/companies", get(companies::list).put(companies::choose))
        .route("/companies/view", put(companies::set_view))
        .route("/companies/overview", get(companies::overview))
        .route("/companies/balances", get(companies::balances))
        .route("/companies/parties", get(companies::parties))
        .route("/companies/parties/{id}", get(companies::party))
        .route("/companies/parties/{id}/share", get(share::get_share).post(share::share))
        .route("/companies/parties/{id}/statement.pdf", get(share::statement_pdf))
        .route("/companies/stock", get(companies::stock))
        .route("/companies/products/{id}", get(companies::product))
        .route("/companies/links", get(companies::links).post(companies::decide))
        .route("/sales/settings", get(sales::get_settings).put(sales::put_settings))
        .route("/sales/docs", get(sales::list_docs).post(sales::create_doc))
        .route("/sales/docs/{id}", get(sales::get_doc).patch(sales::update_doc))
        .route("/sales/docs/{id}/invoices", get(sales::doc_invoices).post(sales::decide_invoice))
        .route("/sales/docs/{id}/{action}", post(sales::doc_action))
        .route("/sales/quote", get(sales::quote))
        .route("/sales/invoices-for-party", get(sales::invoices_for_party))
        .route("/sales/offline-pack", get(sales::offline_pack))
        .route("/sales/pending", get(sales::pending))
        .route("/sales/schemes", get(sales::list_schemes).post(sales::create_scheme))
        .route("/sales/schemes/{id}/archive", post(sales::archive_scheme))
        // Dispatch (Phase 5b). Nothing here writes to Tally.
        .route("/dispatch", get(dispatch::list).post(dispatch::create))
        .route("/dispatch/ready", get(dispatch::ready))
        .route("/dispatch/picklist", get(dispatch::picklist))
        .route("/dispatch/transporters", get(dispatch::list_transporters).post(dispatch::create_transporter))
        .route("/dispatch/transporters/{id}/archive", post(dispatch::archive_transporter))
        .route("/dispatch/{id}", get(dispatch::get).patch(dispatch::update))
        .route("/dispatch/{id}/{action}", post(dispatch::action))
        // Routes (beats), visit plans and field visits (Phase 5c). Nothing here writes to Tally.
        .route("/routes", get(routes::list_routes).post(routes::create_route))
        .route("/routes/{id}", get(routes::get_route).patch(routes::update_route))
        .route("/routes/{id}/archive", post(routes::archive_route))
        .route("/visit-plans", get(routes::get_plan).put(routes::put_plan))
        .route("/visit-plans/load-route", post(routes::load_route_into_plan))
        .route("/visit-plans/stops/{id}/{action}", post(routes::stop_action))
        .route("/visits", get(routes::list_visits).post(routes::create_visit))
        .route("/visits/offline-pack", get(routes::offline_pack))
        .route("/visits/{id}", get(routes::get_visit).patch(routes::update_visit))
        .route("/visits/{id}/cancel", post(routes::cancel_visit))
        .route("/parties/{id}/visits", get(routes::party_visits))
        .route("/parties/{id}/location", post(routes::set_party_location))
        // Purchase bills by scan (P1): scan, read and check. Nothing here writes to Tally.
        .route("/purchases/settings", get(purchases::get_settings).put(purchases::put_settings))
        .route("/purchases/bills", get(purchases::list_bills).post(purchases::create_bill))
        .route("/purchases/bills/{id}", get(purchases::get_bill).patch(purchases::update_bill))
        .route("/purchases/bills/{id}/{action}", post(purchases::bill_action))
        // Attachments (Phase 5d): photos and bill copies, kept in Vahikosha only, never in Tally.
        // Uploads are raw bytes up to 10 MB (PDF) plus a little room; this route only.
        .route(
            "/attachments",
            get(attachments::list).post(attachments::upload).layer(DefaultBodyLimit::max(attachments::BODY_LIMIT)),
        )
        .route("/attachments/{id}/file", get(attachments::get_file))
        .route("/attachments/{id}/remove", post(attachments::remove));

    // The Tally connector's own calls. Uploads of a month of vouchers can be several megabytes.
    let connector = Router::new()
        .route("/link", post(connector::link))
        .route("/hello", post(connector::hello))
        .route("/wait", post(connector::wait))
        .route("/runs", post(connector::start_run))
        .route("/runs/{run_id}/rows", post(connector::upload_rows))
        .route("/runs/{run_id}/present", post(connector::upload_present))
        .route("/runs/{run_id}/finish", post(connector::finish_run))
        .route("/pushes", post(push::connector_jobs))
        .route("/pushes/{id}/sent", post(push::connector_sent))
        .route("/pushes/{id}/result", post(push::connector_result))
        .layer(DefaultBodyLimit::max(48 * 1024 * 1024));

    let api = Router::new()
        .route("/health", get(health))
        .route("/setup", post(setup::setup))
        .route("/auth/challenge", get(auth_routes::challenge))
        .route("/auth/login", post(auth_routes::login))
        .route("/auth/logout", post(auth_routes::logout))
        .route("/auth/password", post(auth_routes::change_password))
        .route("/auth/app-code/setup", post(auth_routes::app_code_setup))
        .route(
            "/auth/app-code/confirm",
            post(auth_routes::app_code_confirm),
        )
        .route("/me", get(auth_routes::me))
        .route("/workspaces", post(workspaces::create_workspace))
        .route("/pair", post(devices::pair))
        // A shared catalogue, opened from its link without signing in (while the link is on).
        .route("/public/catalogue/{token}", get(catalogue::public_catalogue))
        .route("/public/catalogue/{token}/pdf", get(catalogue::public_pdf))
        .route("/public/catalogue/{token}/photos/{iid}", get(catalogue::public_photo))
        .nest("/w/{ws}", ws)
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .nest("/connector", connector);

    Router::new().nest("/api/v1", api).with_state(state)
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
    schema_version: i64,
    setup_complete: bool,
    server_id: Option<String>,
    cert_fingerprint: Option<String>,
    /// The online server (first-run setup asks for the one-time setup code).
    online: bool,
}

async fn health(State(state): State<AppState>) -> ApiResult<Json<Health>> {
    let fp = state.0.cert_fingerprint.clone();
    let online = state.0.online.load(std::sync::atomic::Ordering::Relaxed);
    state
        .db(move |s| {
            let schema = s.store.schema_version()?;
            let server_id: Option<String> = s.store.read(|c| {
                c.query_row("SELECT id FROM server_identity", [], |r| r.get(0))
                    .optional()
            })?;
            Ok(Json(Health {
                status: "ok",
                version: env!("CARGO_PKG_VERSION"),
                schema_version: schema,
                setup_complete: server_id.is_some(),
                server_id,
                cert_fingerprint: if online { None } else { fp },
                online,
            }))
        })
        .await
}

// ---------- shared helpers ----------

#[derive(Debug, Deserialize)]
pub struct DeviceInfo {
    pub name: String,
    pub platform: String,
    pub os_version: Option<String>,
    pub app_version: Option<String>,
    /// Base64 SEC1 P-256 public key made on the device.
    pub public_key: String,
}

impl DeviceInfo {
    pub fn validate(&self) -> ApiResult<()> {
        if self.name.trim().is_empty() || self.name.len() > 100 {
            return Err(ApiError::BadRequest(
                "device name is required (up to 100 characters)".into(),
            ));
        }
        if !matches!(self.platform.as_str(), "windows" | "android" | "browser") {
            return Err(ApiError::BadRequest(
                "platform must be windows, android or browser".into(),
            ));
        }
        Ok(())
    }
}

/// Find the device by its key fingerprint, or register it. Returns the device ID.
pub fn upsert_device(c: &Connection, d: &DeviceInfo, public_key_sec1: &[u8]) -> ApiResult<String> {
    let fp = crate::auth::fingerprint(public_key_sec1);
    let now = now_ms();
    if let Some(id) = c
        .query_row(
            "SELECT id FROM device WHERE key_fingerprint = ?1",
            [&fp],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        c.execute(
            "UPDATE device SET name = ?1, os_version = ?2, app_version = ?3, last_seen_at = ?4 WHERE id = ?5",
            params![d.name.trim(), d.os_version, d.app_version, now, id],
        )?;
        return Ok(id);
    }
    let id = new_id();
    c.execute(
        "INSERT INTO device (id, name, platform, os_version, app_version, public_key, key_fingerprint, registered_at, last_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![id, d.name.trim(), d.platform, d.os_version, d.app_version, public_key_sec1, fp, now],
    )?;
    Ok(id)
}

pub fn device_event(
    c: &Connection,
    device_id: &str,
    ws: Option<&str>,
    kind: &str,
    actor: Option<&str>,
    detail: Value,
) -> ApiResult<()> {
    c.execute(
        "INSERT INTO device_event (id, device_id, workspace_id, kind, actor_user_id, at, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![new_id(), device_id, ws, kind, actor, now_ms(), detail.to_string()],
    )?;
    Ok(())
}

/// Copy the built-in role templates into a new workspace. Returns role code -> role ID.
pub fn seed_roles(c: &Connection, workspace_id: &str) -> ApiResult<HashMap<&'static str, String>> {
    let now = now_ms();
    let mut ids = HashMap::new();
    for t in ROLE_TEMPLATES {
        let id = new_id();
        c.execute(
            "INSERT INTO role (id, workspace_id, code, name, description, is_system, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6)",
            params![id, workspace_id, t.code, t.name, t.description, now],
        )?;
        for (m, a, s) in (t.grants)() {
            c.execute(
                "INSERT INTO role_permission (role_id, module, action, scope) VALUES (?1, ?2, ?3, ?4)",
                params![id, m, a, s.as_str()],
            )?;
        }
        ids.insert(t.code, id);
    }
    Ok(ids)
}

#[derive(Debug, Deserialize, Default)]
pub struct WorkspaceInput {
    pub name: String,
    pub business_type: Option<String>,
    pub gstin: Option<String>,
    pub pan: Option<String>,
    pub state_code: Option<String>,
    pub financial_year_start_month: Option<i64>,
}

pub fn clean_upper(v: &Option<String>) -> Option<String> {
    v.as_ref()
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty())
}

impl WorkspaceInput {
    /// The PAN as given, else the one inside the GSTIN.
    pub fn pan_or_from_gstin(&self) -> Option<String> {
        clean_upper(&self.pan).or_else(|| clean_upper(&self.gstin).and_then(|g| g.get(2..12).map(str::to_string)))
    }
    /// The state as given, else the GSTIN's first two digits.
    pub fn state_or_from_gstin(&self) -> Option<String> {
        self.state_code.clone().filter(|s| !s.trim().is_empty()).or_else(|| clean_upper(&self.gstin).and_then(|g| g.get(0..2).map(str::to_string)))
    }
    pub fn validate(&self) -> ApiResult<()> {
        if self.name.trim().is_empty() || self.name.len() > 200 {
            return Err(ApiError::BadRequest(
                "business name is required (up to 200 characters)".into(),
            ));
        }
        if let Some(g) = clean_upper(&self.gstin)
            && !valid_gstin(&g)
        {
            return Err(ApiError::BadRequest("GSTIN is not valid".into()));
        }
        if let Some(p) = clean_upper(&self.pan)
            && !valid_pan(&p)
        {
            return Err(ApiError::BadRequest("PAN is not valid".into()));
        }
        if let Some(m) = self.financial_year_start_month
            && !(1..=12).contains(&m)
        {
            return Err(ApiError::BadRequest(
                "financial year start month must be 1 to 12".into(),
            ));
        }
        Ok(())
    }
}

pub fn valid_pan(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() == 10
        && b[..5].iter().all(u8::is_ascii_uppercase)
        && b[5..9].iter().all(u8::is_ascii_digit)
        && b[9].is_ascii_uppercase()
}

/// GSTIN: 2-digit state, 10-char PAN, entity digit, 'Z' (usually), and a mod-36 check character.
pub fn valid_gstin(g: &str) -> bool {
    const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let b = g.as_bytes();
    if b.len() != 15 || !b[..2].iter().all(u8::is_ascii_digit) || !valid_pan(&g[2..12]) {
        return false;
    }
    let mut sum = 0u32;
    for (i, ch) in b[..14].iter().enumerate() {
        let Some(v) = CHARS.iter().position(|c| c == ch) else {
            return false;
        };
        let factor = if i % 2 == 0 { 1 } else { 2 };
        let p = v as u32 * factor;
        sum += p / 36 + p % 36;
    }
    let check = (36 - sum % 36) % 36;
    b[14] == CHARS[check as usize]
}

pub fn ok() -> Json<Value> {
    Json(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gstin_and_pan_checks() {
        assert!(valid_pan("ABCDE1234F"));
        assert!(!valid_pan("ABCD1234F0"));
        // Real-format sample with a correct check digit.
        assert!(valid_gstin("27AAPFU0939F1ZV"));
        assert!(!valid_gstin("27AAPFU0939F1ZX"));
        assert!(!valid_gstin("27AAPFU0939F1Z"));
    }
}
