//! First-run setup. Works once. On the online server it needs the one-time setup code that the
//! server prints in its log at first start (or `vahikosha-server setup-code`), so nobody else
//! can claim a fresh server; on an office install it works only from the PC itself (loopback).
//! Creates the organisation, the first business, the Owner, the Owner's device on this PC,
//! and the recovery code that the Owner prints and keeps.

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use vk_store::audit::{self, AuditEntry};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::{DeviceInfo, WorkspaceInput, clean_upper, device_event, seed_roles, upsert_device};
use crate::auth::{hash_password, pair_message, parse_public_key, verify_device_signature};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct OwnerInput {
    pub login_id: String,
    pub display_name: String,
    pub password: String,
    pub email: Option<String>,
    pub mobile: Option<String>,
}

#[derive(Deserialize)]
pub struct SetupRequest {
    pub organisation_name: String,
    pub server_name: Option<String>,
    pub workspace: WorkspaceInput,
    /// More companies run by the same Owner, each with its own GSTIN and PAN (Tarun, 3 Dec 2026:
    /// "I have 2 different GST No and PAN, and along with Cash"). Made together with the first.
    #[serde(default)]
    pub more_workspaces: Vec<WorkspaceInput>,
    /// With more than one company: "together" (all in one window, the default) or "separate".
    #[serde(default)]
    pub companies_view: Option<String>,
    pub owner: OwnerInput,
    pub device: DeviceInfo,
    /// Signature over "vahikosha-pair-v1:SETUP:<public_key>" proving the device holds its private key.
    pub signature: String,
    /// The one-time setup code (online server only).
    pub setup_code: Option<String>,
}

const SETUP_CODE_FILE: &str = "setup-code.sha256";

/// Make a new one-time setup code and keep only its hash. Returns the code to show the operator.
pub fn new_setup_code(data_dir: &std::path::Path) -> std::io::Result<String> {
    let code = super::devices::new_pairing_code();
    std::fs::write(
        data_dir.join(SETUP_CODE_FILE),
        super::devices::code_hash(&code),
    )?;
    Ok(code)
}

pub fn setup_code_pending(data_dir: &std::path::Path) -> bool {
    data_dir.join(SETUP_CODE_FILE).exists()
}

fn check_setup_code(data_dir: &std::path::Path, given: Option<&str>) -> ApiResult<()> {
    let want = std::fs::read_to_string(data_dir.join(SETUP_CODE_FILE)).map_err(|_| {
        ApiError::Denied(
            "setup_code_missing",
            "make a setup code on the server first: vahikosha-server setup-code".into(),
        )
    })?;
    let got = super::devices::code_hash(given.unwrap_or(""));
    let same = want.trim().len() == got.len()
        && want
            .trim()
            .bytes()
            .zip(got.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !same {
        return Err(ApiError::Denied(
            "invalid_setup_code",
            "the setup code is wrong; it is in the server's log, or make a new one with: vahikosha-server setup-code".into(),
        ));
    }
    Ok(())
}

#[derive(Serialize)]
pub struct SetupResponse {
    pub recovery_code: String,
    pub organisation_id: String,
    pub workspace_id: String,
    pub user_id: String,
    pub device_id: String,
}

pub fn validate_login_id(id: &str) -> ApiResult<String> {
    let id = id.trim().to_lowercase();
    let ok = (3..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'));
    if !ok {
        return Err(ApiError::BadRequest(
            "user ID must be 3 to 64 characters: letters, digits, dot, dash, underscore or @"
                .into(),
        ));
    }
    Ok(id)
}

pub async fn setup(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(req): Json<SetupRequest>,
) -> ApiResult<Json<SetupResponse>> {
    if state.0.online.load(std::sync::atomic::Ordering::Relaxed) {
        check_setup_code(&state.0.data_dir, req.setup_code.as_deref())?;
    } else if !addr.ip().is_loopback() {
        return Err(ApiError::Denied(
            "setup_local_only",
            "first-run setup can only be done on the office PC itself".into(),
        ));
    }
    if req.organisation_name.trim().is_empty() {
        return Err(ApiError::BadRequest("organisation name is required".into()));
    }
    req.workspace.validate()?;
    let mut names = vec![req.workspace.name.trim().to_lowercase()];
    for w in &req.more_workspaces {
        w.validate()?;
        let n = w.name.trim().to_lowercase();
        if names.contains(&n) {
            return Err(ApiError::BadRequest(format!("two companies are named \"{}\"", w.name.trim())));
        }
        names.push(n);
    }
    if req.more_workspaces.len() > 49 {
        return Err(ApiError::BadRequest("up to 50 companies can be added at setup".into()));
    }
    if !matches!(req.companies_view.as_deref(), None | Some("together") | Some("separate")) {
        return Err(ApiError::BadRequest("show companies together or separately".into()));
    }
    req.device.validate()?;
    let login_id = validate_login_id(&req.owner.login_id)?;
    if req.owner.display_name.trim().is_empty() {
        return Err(ApiError::BadRequest("owner name is required".into()));
    }
    let (pk, _) = parse_public_key(&req.device.public_key)?;
    if !verify_device_signature(
        &pk,
        &pair_message("SETUP", &req.device.public_key),
        &req.signature,
    ) {
        return Err(ApiError::BadRequest("device signature is not valid".into()));
    }
    // Hash outside the database lock: Argon2id deliberately takes a moment.
    let password_hash = tokio::task::spawn_blocking({
        let pw = req.owner.password.clone();
        move || hash_password(&pw)
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))??;

    state
        .db(move |s| {
            s.store.write(|tx| {
                let done: i64 = tx.query_row("SELECT count(*) FROM organisation", [], |r| r.get(0))?;
                if done > 0 {
                    return Err(ApiError::Conflict("setup is already complete".into()));
                }
                let now = now_ms();
                tx.execute(
                    "INSERT INTO server_identity (id, name, created_at) VALUES (?1, ?2, ?3)",
                    params![new_id(), req.server_name.as_deref().unwrap_or("Office PC"), now],
                )?;
                let org_id = new_id();
                tx.execute(
                    "INSERT INTO organisation (id, name, companies_view, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                    params![org_id, req.organisation_name.trim(), req.companies_view.as_deref().unwrap_or("together"), now],
                )?;
                let ws_id = new_id();
                let w = &req.workspace;
                tx.execute(
                    "INSERT INTO workspace (id, organisation_id, name, business_type, gstin, pan, state_code,
                                            financial_year_start_month, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                    params![
                        ws_id,
                        org_id,
                        w.name.trim(),
                        w.business_type,
                        clean_upper(&w.gstin),
                        w.pan_or_from_gstin(),
                        w.state_or_from_gstin(),
                        w.financial_year_start_month.unwrap_or(4),
                        now
                    ],
                )?;
                let roles = seed_roles(tx, &ws_id)?;
                let user_id = new_id();
                tx.execute(
                    "INSERT INTO app_user (id, login_id, display_name, email, mobile, password_hash, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                    params![user_id, login_id, req.owner.display_name.trim(), req.owner.email, req.owner.mobile, password_hash, now],
                )?;
                tx.execute(
                    "INSERT INTO workspace_member (id, workspace_id, user_id, role_id, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                    params![new_id(), ws_id, user_id, roles["owner"], now],
                )?;
                let device_id = upsert_device(tx, &req.device, &pk)?;
                let att_id = new_id();
                tx.execute(
                    "INSERT INTO device_attachment (id, device_id, workspace_id, user_id, status, requested_at,
                                                    decided_at, decided_by, decision_note, activated_at)
                     VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5, ?4, 'Owner device, attached at setup', ?5)",
                    params![att_id, device_id, ws_id, user_id, now],
                )?;
                device_event(tx, &device_id, Some(&ws_id), "attached_at_setup", Some(&user_id), json!({ "attachment_id": att_id }))?;
                for m in &req.more_workspaces {
                    let mid = new_id();
                    tx.execute(
                        "INSERT INTO workspace (id, organisation_id, name, business_type, gstin, pan, state_code,
                                                financial_year_start_month, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                        params![mid, org_id, m.name.trim(), m.business_type, clean_upper(&m.gstin), m.pan_or_from_gstin(), m.state_or_from_gstin(),
                                m.financial_year_start_month.or(w.financial_year_start_month).unwrap_or(4), now],
                    )?;
                    let r = seed_roles(tx, &mid)?;
                    tx.execute(
                        "INSERT INTO workspace_member (id, workspace_id, user_id, role_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                        params![new_id(), mid, user_id, r["owner"], now],
                    )?;
                    let a = new_id();
                    tx.execute(
                        "INSERT INTO device_attachment (id, device_id, workspace_id, user_id, status, requested_at,
                                                        decided_at, decided_by, decision_note, activated_at)
                         VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5, ?4, 'Owner device, attached at setup', ?5)",
                        params![a, device_id, mid, user_id, now],
                    )?;
                    device_event(tx, &device_id, Some(&mid), "attached_at_setup", Some(&user_id), json!({ "attachment_id": a }))?;
                    audit::append(tx, &AuditEntry {
                        workspace_id: Some(&mid), actor_user_id: Some(&user_id), actor_device_id: Some(&device_id),
                        action: "workspace.created", entity_type: "workspace", entity_id: Some(&mid),
                        detail: json!({ "name": m.name.trim(), "at_setup": true }),
                    })?;
                }
                audit::append(
                    tx,
                    &AuditEntry {
                        workspace_id: Some(&ws_id),
                        actor_user_id: Some(&user_id),
                        actor_device_id: Some(&device_id),
                        action: "setup.complete",
                        entity_type: "organisation",
                        entity_id: Some(&org_id),
                        detail: json!({ "workspace": w.name.trim(), "owner": login_id }),
                    },
                )?;
                // Wrap the database key with a fresh recovery code before committing.
                let recovery_code =
                    s.keys.create_recovery(&s.db_key).map_err(|e| ApiError::Internal(e.to_string()))?;
                let _ = std::fs::remove_file(s.data_dir.join(SETUP_CODE_FILE));
                Ok(Json(SetupResponse { recovery_code, organisation_id: org_id, workspace_id: ws_id, user_id, device_id }))
            })
        })
        .await
}
