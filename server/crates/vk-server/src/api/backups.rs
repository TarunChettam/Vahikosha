//! Backups made on the office PC. Server-wide (the whole office database), so they are
//! checked against the `data` permission of the business the person is working in.

use axum::Json;
use axum::extract::State;
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::backup::{self, BackupError};
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Inner};
use crate::ws::WsCtx;

impl From<BackupError> for ApiError {
    fn from(e: BackupError) -> Self {
        match e {
            BackupError::NoRecovery => ApiError::Conflict(e.to_string()),
            other => ApiError::Internal(other.to_string()),
        }
    }
}

fn server_id(s: &Inner) -> Option<String> {
    s.store
        .read(|c| {
            c.query_row("SELECT id FROM server_identity", [], |r| r.get(0))
                .optional()
        })
        .ok()
        .flatten()
}

/// Make one backup now (used by the button and by the daily schedule).
pub fn make_backup(s: &Inner, kind: &str) -> Result<backup::Manifest, BackupError> {
    backup::create(&s.store, &s.db_key, &s.data_dir, server_id(s), kind)
}

pub async fn list_backups(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("data", "view")?;
    state
        .db(|s| {
            let list = backup::list(&s.data_dir)?;
            Ok(Json(json!({
                "backups": list,
                "folder": backup::backups_dir(&s.data_dir).display().to_string(),
                "keep": backup::KEEP,
            })))
        })
        .await
}

pub async fn create_backup(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("data", "create")?;
    state
        .db(move |s| {
            let m = make_backup(s, "manual")?;
            s.store.write(|tx| {
                ctx.audit(tx, "backup.created", "backup", Some(&m.id), json!({ "kind": "manual", "audit_entries": m.audit_entries }))
            })?;
            Ok(Json(json!({ "id": m.id, "created_at": m.created_at, "schema_version": m.schema_version })))
        })
        .await
}
