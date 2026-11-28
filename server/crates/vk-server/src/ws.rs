//! Workspace context: who is calling, in which workspace, with which permissions.
//! Every workspace route resolves this first, so isolation between businesses and
//! permission checks happen on the server for every request.

use std::collections::HashMap;

use axum::extract::{FromRequestParts, Path};
use axum::http::request::Parts;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use vk_store::audit::{self, AuditEntry};
use vk_store::clock::now_ms;

use crate::auth::{AuthCtx, FullAuth};
use crate::error::{ApiError, ApiResult};
use crate::perms::{PermSet, Scope};
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct WsCtx {
    pub auth: AuthCtx,
    pub workspace_id: String,
    pub member_id: String,
    pub role_code: String,
    pub perms: PermSet,
    /// Branches this member is limited to; empty = all branches.
    pub branches: Vec<String>,
}

impl WsCtx {
    pub fn require(&self, module: &str, action: &str) -> ApiResult<Scope> {
        self.perms.scope(module, action).ok_or(ApiError::Forbidden)
    }

    pub fn audit(
        &self,
        c: &Connection,
        action: &str,
        entity_type: &str,
        entity_id: Option<&str>,
        detail: Value,
    ) -> ApiResult<()> {
        audit::append(
            c,
            &AuditEntry {
                workspace_id: Some(&self.workspace_id),
                actor_user_id: Some(&self.auth.user_id),
                actor_device_id: Some(&self.auth.device_id),
                action,
                entity_type,
                entity_id,
                detail,
            },
        )?;
        Ok(())
    }
}

impl FromRequestParts<AppState> for WsCtx {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let FullAuth(auth) = FullAuth::from_request_parts(parts, state).await?;
        let Path(params) = Path::<HashMap<String, String>>::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::NotFound)?;
        let ws = params.get("ws").cloned().ok_or(ApiError::NotFound)?;
        state.db(move |s| s.store.read(|c| load(c, auth, ws))).await
    }
}

pub fn load(c: &Connection, auth: AuthCtx, ws: String) -> ApiResult<WsCtx> {
    // Not a member, or the workspace does not exist: answer the same way, so IDs cannot be probed.
    let (member_id, role_id, role_code): (String, String, String) = c
        .query_row(
            "SELECT m.id, m.role_id, r.code
             FROM workspace_member m
             JOIN role r ON r.id = m.role_id
             JOIN workspace w ON w.id = m.workspace_id
             WHERE m.workspace_id = ?1 AND m.user_id = ?2 AND m.status = 'active' AND w.deleted_at IS NULL",
            params![ws, auth.user_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(ApiError::NotFound)?;

    // This device must be approved for this person in this workspace.
    let device_ok: i64 = c.query_row(
        "SELECT count(*) FROM device_attachment WHERE device_id = ?1 AND workspace_id = ?2 AND user_id = ?3 AND status = 'active'",
        params![auth.device_id, ws, auth.user_id],
        |r| r.get(0),
    )?;
    if device_ok == 0 {
        return Err(ApiError::Denied(
            "device_not_approved",
            "this device is not approved for this business".into(),
        ));
    }

    if role_code == "support" {
        let now = now_ms();
        let granted: i64 = c.query_row(
            "SELECT count(*) FROM support_access_grant
             WHERE workspace_id = ?1 AND support_user = ?2 AND revoked_at IS NULL AND starts_at <= ?3 AND expires_at > ?3",
            params![ws, auth.user_id, now],
            |r| r.get(0),
        )?;
        if granted == 0 {
            return Err(ApiError::Denied(
                "support_access_not_granted",
                "the Owner has not granted support access".into(),
            ));
        }
    }

    let mut stmt =
        c.prepare("SELECT module, action, scope FROM role_permission WHERE role_id = ?1")?;
    let perms = PermSet::from_rows(
        stmt.query_map([&role_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?,
    );
    let mut stmt = c.prepare("SELECT branch_id FROM member_branch WHERE member_id = ?1")?;
    let branches = stmt
        .query_map([&member_id], |r| r.get(0))?
        .collect::<Result<Vec<String>, _>>()?;

    Ok(WsCtx {
        auth,
        workspace_id: ws,
        member_id,
        role_code,
        perms,
        branches,
    })
}
