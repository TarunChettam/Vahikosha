use axum::Json;
use axum::extract::State;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vk_store::audit::{self, AuditEntry};
use vk_store::clock::now_ms;

use super::ok;
use crate::auth::{
    AuthCtx, LOCK_MS, MAX_FAILED_LOGINS, create_session, hash_password, login_message,
    new_challenge, take_challenge, totp_for, verify_device_signature, verify_password,
};
use crate::error::{ApiError, ApiResult};
use crate::keys;
use crate::state::AppState;

pub async fn challenge(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "nonce": new_challenge(&state), "expires_in_ms": crate::auth::CHALLENGE_MS }))
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub login_id: String,
    pub password: String,
    pub device_id: String,
    pub nonce: String,
    /// Device signature over "vahikosha-login-v1:<nonce>".
    pub signature: String,
    pub app_code: Option<String>,
}

#[derive(Serialize)]
pub struct LoginResponse {
    pub token: String,
    pub expires_at: i64,
    pub user_id: String,
    /// True when an Owner or Administrator must set up their app code before doing anything else.
    pub app_code_setup_required: bool,
    pub must_change_password: bool,
}

/// A real hash checked when the user ID does not exist, so a wrong user ID takes as long as a wrong password.
fn dummy_hash() -> String {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| hash_password("timing-equaliser-not-a-real-password").expect("hash"))
        .clone()
}

pub async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Json<LoginResponse>> {
    if !take_challenge(&state, &req.nonce) {
        return Err(ApiError::Denied(
            "challenge_expired",
            "sign-in took too long; try again".into(),
        ));
    }
    // The device first: it must be registered and prove it holds its key (a signature over this
    // one-time challenge). Only then is the password looked at, so someone on the internet without
    // an approved device can neither guess passwords nor lock a person out with wrong ones.
    {
        let (device_id, nonce, sig) = (
            req.device_id.clone(),
            req.nonce.clone(),
            req.signature.clone(),
        );
        let device_ok = state
            .db(move |s| {
                let pk: Option<Vec<u8>> = s.store.read(|c| {
                    c.query_row(
                        "SELECT public_key FROM device WHERE id = ?1",
                        [&device_id],
                        |r| r.get(0),
                    )
                    .optional()
                })?;
                Ok(pk.is_some_and(|pk| verify_device_signature(&pk, &login_message(&nonce), &sig)))
            })
            .await?;
        if !device_ok {
            return Err(ApiError::Denied(
                "device_not_recognised",
                "this device is not registered or its key does not match".into(),
            ));
        }
    }
    let login_id = req.login_id.trim().to_lowercase();
    type UserRow = (
        String,
        String,
        i64,
        Option<i64>,
        i64,
        Option<Vec<u8>>,
        Option<i64>,
        i64,
    );
    let user: Option<UserRow> = {
        let login_id = login_id.clone();
        state
            .db(move |s| {
                Ok(s.store.read(|c| {
                    c.query_row(
                        "SELECT id, password_hash, failed_logins, locked_until, totp_enabled, totp_secret_enc,
                                totp_last_step, must_change_password
                         FROM app_user WHERE login_id = ?1 AND status = 'active'",
                        [&login_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
                    )
                    .optional()
                })?)
            })
            .await?
    };

    let now = now_ms();
    let hash = user
        .as_ref()
        .map(|u| u.1.clone())
        .unwrap_or_else(dummy_hash);
    let pw = req.password.clone();
    let pw_ok = tokio::task::spawn_blocking(move || verify_password(&pw, &hash))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let Some((
        user_id,
        _,
        failed,
        locked_until,
        totp_enabled,
        totp_secret,
        totp_last_step,
        must_change,
    )) = user
    else {
        return Err(ApiError::Denied(
            "invalid_credentials",
            "user ID or password is wrong".into(),
        ));
    };
    if locked_until.is_some_and(|t| t > now) {
        return Err(ApiError::Locked);
    }

    let record_failure = |state: AppState, user_id: String, failed: i64| async move {
        let failed = failed + 1;
        let lock = (failed >= MAX_FAILED_LOGINS).then_some(now_ms() + LOCK_MS);
        let _ = state
            .db(move |s| {
                s.store.write(|tx| {
                    tx.execute(
                        "UPDATE app_user SET failed_logins = ?1, locked_until = ?2 WHERE id = ?3",
                        params![if lock.is_some() { 0 } else { failed }, lock, user_id],
                    )?;
                    audit::append(
                        tx,
                        &AuditEntry {
                            actor_user_id: Some(&user_id),
                            action: if lock.is_some() {
                                "auth.locked"
                            } else {
                                "auth.failed"
                            },
                            entity_type: "user",
                            entity_id: Some(&user_id),
                            ..Default::default()
                        },
                    )?;
                    Ok::<_, ApiError>(())
                })
            })
            .await;
    };

    if !pw_ok {
        record_failure(state.clone(), user_id.clone(), failed).await;
        return Err(ApiError::Denied(
            "invalid_credentials",
            "user ID or password is wrong".into(),
        ));
    }

    // Device (its key was checked above): it must be approved for this person.
    let device_id = req.device_id.clone();
    let uid = user_id.clone();
    let (statuses, needs_app_code): (Vec<String>, bool) = state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare("SELECT status FROM device_attachment WHERE device_id = ?1 AND user_id = ?2")?;
                let statuses = stmt.query_map(params![device_id, uid], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
                let admin: i64 = c.query_row(
                    "SELECT count(*) FROM workspace_member m JOIN role r ON r.id = m.role_id
                     WHERE m.user_id = ?1 AND m.status = 'active' AND r.code IN ('owner','administrator')",
                    [&uid],
                    |r| r.get(0),
                )?;
                Ok::<_, ApiError>((statuses, admin > 0))
            })
        })
        .await?;
    if !statuses.iter().any(|s| s == "active") {
        let (code, msg) = if statuses.iter().any(|s| s == "pending") {
            (
                "device_pending",
                "this device is waiting for the Owner's approval",
            )
        } else if statuses.iter().any(|s| s == "revoked") {
            (
                "device_revoked",
                "this device has been revoked; ask the Owner to re-approve it",
            )
        } else {
            (
                "device_not_attached",
                "this device is not attached to your account",
            )
        };
        return Err(ApiError::Denied(code, msg.into()));
    }

    // App code (TOTP).
    let mut accepted_step = None;
    if totp_enabled == 1 {
        let Some(code) = req
            .app_code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        else {
            return Err(ApiError::Denied(
                "app_code_required",
                "enter the 6-digit code from your authenticator app".into(),
            ));
        };
        let secret = totp_secret
            .and_then(|s| keys::open(&state.0.totp_key, &s))
            .ok_or_else(|| ApiError::Internal("app code secret unreadable".into()))?;
        let totp = totp_for(&secret, &login_id)?;
        let step_now = (now / 1000) as u64 / 30;
        // Accept the current step and one either side (clock drift), but never a step already used.
        let matched = [step_now.saturating_sub(1), step_now, step_now + 1]
            .into_iter()
            .find(|st| {
                totp.generate(st * 30) == code
                    && totp_last_step.is_none_or(|last| (*st as i64) > last)
            });
        match matched {
            Some(st) => accepted_step = Some(st as i64),
            None => {
                record_failure(state.clone(), user_id.clone(), failed).await;
                return Err(ApiError::Denied(
                    "app_code_invalid",
                    "the app code is wrong or already used".into(),
                ));
            }
        }
    }
    let restricted = needs_app_code && totp_enabled == 0;

    let (uid, did) = (user_id.clone(), req.device_id.clone());
    let (token, expires_at) = state
        .db(move |s| {
            s.store.write(|tx| {
                tx.execute(
                    "UPDATE app_user SET failed_logins = 0, locked_until = NULL, totp_last_step = COALESCE(?1, totp_last_step) WHERE id = ?2",
                    params![accepted_step, uid],
                )?;
                tx.execute("UPDATE device SET last_seen_at = ?1 WHERE id = ?2", params![now_ms(), did])?;
                let out = create_session(tx, &uid, &did, restricted)?;
                audit::append(
                    tx,
                    &AuditEntry {
                        actor_user_id: Some(&uid),
                        actor_device_id: Some(&did),
                        action: "auth.login",
                        entity_type: "user",
                        entity_id: Some(&uid),
                        detail: json!({ "restricted": restricted }),
                        ..Default::default()
                    },
                )?;
                Ok::<_, ApiError>(out)
            })
        })
        .await?;

    Ok(Json(LoginResponse {
        token,
        expires_at,
        user_id,
        app_code_setup_required: restricted,
        must_change_password: must_change == 1,
    }))
}

pub async fn logout(State(state): State<AppState>, ctx: AuthCtx) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                tx.execute(
                    "UPDATE device_session SET revoked_at = ?1 WHERE id = ?2",
                    params![now_ms(), ctx.session_id],
                )?;
                Ok::<_, ApiError>(())
            })
        })
        .await?;
    Ok(ok())
}

#[derive(Deserialize)]
pub struct ChangePassword {
    pub current_password: String,
    pub new_password: String,
}

pub async fn change_password(
    State(state): State<AppState>,
    ctx: AuthCtx,
    Json(req): Json<ChangePassword>,
) -> ApiResult<Json<Value>> {
    let uid = ctx.user_id.clone();
    let hash: String = state
        .db(move |s| {
            Ok(s.store.read(|c| {
                c.query_row(
                    "SELECT password_hash FROM app_user WHERE id = ?1",
                    [&uid],
                    |r| r.get(0),
                )
            })?)
        })
        .await?;
    let (cur, new) = (req.current_password.clone(), req.new_password.clone());
    let new_hash = tokio::task::spawn_blocking(move || -> ApiResult<String> {
        if !verify_password(&cur, &hash) {
            return Err(ApiError::Denied(
                "invalid_credentials",
                "current password is wrong".into(),
            ));
        }
        if cur == new {
            return Err(ApiError::BadRequest(
                "new password must be different".into(),
            ));
        }
        hash_password(&new)
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))??;
    state
        .db(move |s| {
            s.store.write(|tx| {
                tx.execute(
                    "UPDATE app_user SET password_hash = ?1, must_change_password = 0, updated_at = ?2, version = version + 1 WHERE id = ?3",
                    params![new_hash, now_ms(), ctx.user_id],
                )?;
                // Sign out every other session of this person.
                tx.execute(
                    "UPDATE device_session SET revoked_at = ?1 WHERE user_id = ?2 AND id <> ?3 AND revoked_at IS NULL",
                    params![now_ms(), ctx.user_id, ctx.session_id],
                )?;
                audit::append(
                    tx,
                    &AuditEntry {
                        actor_user_id: Some(&ctx.user_id),
                        actor_device_id: Some(&ctx.device_id),
                        action: "auth.password_changed",
                        entity_type: "user",
                        entity_id: Some(&ctx.user_id),
                        ..Default::default()
                    },
                )?;
                Ok::<_, ApiError>(())
            })
        })
        .await?;
    Ok(ok())
}

/// Start app-code setup: make a new secret and return it for the authenticator app.
/// The code is not active until confirmed, so a half-finished setup never locks anyone out.
pub async fn app_code_setup(State(state): State<AppState>, ctx: AuthCtx) -> ApiResult<Json<Value>> {
    let secret = totp_rs::Secret::generate_secret()
        .to_bytes()
        .map_err(|e| ApiError::Internal(format!("{e:?}")))?;
    let uid = ctx.user_id.clone();
    let sealed = keys::seal(&state.0.totp_key, &secret);
    let login_id: String = state
        .db(move |s| {
            s.store.write(|tx| {
                let enabled: i64 = tx.query_row(
                    "SELECT totp_enabled FROM app_user WHERE id = ?1",
                    [&uid],
                    |r| r.get(0),
                )?;
                if enabled == 1 {
                    return Err(ApiError::Conflict("app code is already set up".into()));
                }
                tx.execute(
                    "UPDATE app_user SET totp_secret_enc = ?1 WHERE id = ?2",
                    params![sealed, uid],
                )?;
                Ok(
                    tx.query_row("SELECT login_id FROM app_user WHERE id = ?1", [&uid], |r| {
                        r.get(0)
                    })?,
                )
            })
        })
        .await?;
    let totp = totp_for(&secret, &login_id)?;
    Ok(Json(json!({
        "secret_base32": totp.get_secret_base32(),
        "otpauth_url": totp.get_url(),
    })))
}

#[derive(Deserialize)]
pub struct ConfirmAppCode {
    pub app_code: String,
}

pub async fn app_code_confirm(
    State(state): State<AppState>,
    ctx: AuthCtx,
    Json(req): Json<ConfirmAppCode>,
) -> ApiResult<Json<Value>> {
    let totp_key = state.0.totp_key;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (login_id, enabled, sealed): (String, i64, Option<Vec<u8>>) = tx.query_row(
                    "SELECT login_id, totp_enabled, totp_secret_enc FROM app_user WHERE id = ?1",
                    [&ctx.user_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                if enabled == 1 {
                    return Err(ApiError::Conflict("app code is already set up".into()));
                }
                let secret = sealed
                    .and_then(|s| keys::open(&totp_key, &s))
                    .ok_or_else(|| ApiError::BadRequest("start app-code setup first".into()))?;
                let totp = totp_for(&secret, &login_id)?;
                if !totp.check_current(req.app_code.trim()).unwrap_or(false) {
                    return Err(ApiError::Denied("app_code_invalid", "the app code is wrong".into()));
                }
                let step = (now_ms() / 1000) / 30;
                tx.execute(
                    "UPDATE app_user SET totp_enabled = 1, totp_last_step = ?1, updated_at = ?2, version = version + 1 WHERE id = ?3",
                    params![step, now_ms(), ctx.user_id],
                )?;
                tx.execute("UPDATE device_session SET restricted = 0 WHERE id = ?1", [&ctx.session_id])?;
                audit::append(
                    tx,
                    &AuditEntry {
                        actor_user_id: Some(&ctx.user_id),
                        actor_device_id: Some(&ctx.device_id),
                        action: "auth.app_code_enabled",
                        entity_type: "user",
                        entity_id: Some(&ctx.user_id),
                        ..Default::default()
                    },
                )?;
                Ok(())
            })
        })
        .await?;
    Ok(ok())
}

pub async fn me(State(state): State<AppState>, ctx: AuthCtx) -> ApiResult<Json<Value>> {
    let restricted = ctx.restricted;
    state
        .db(move |s| {
            s.store.read(|c| {
                let user: Value = c.query_row(
                    "SELECT id, login_id, display_name, email, mobile, designation, department, language, timezone,
                            totp_enabled, must_change_password
                     FROM app_user WHERE id = ?1",
                    [&ctx.user_id],
                    |r| {
                        Ok(json!({
                            "id": r.get::<_, String>(0)?, "login_id": r.get::<_, String>(1)?,
                            "display_name": r.get::<_, String>(2)?, "email": r.get::<_, Option<String>>(3)?,
                            "mobile": r.get::<_, Option<String>>(4)?, "designation": r.get::<_, Option<String>>(5)?,
                            "department": r.get::<_, Option<String>>(6)?, "language": r.get::<_, String>(7)?,
                            "timezone": r.get::<_, String>(8)?, "app_code_enabled": r.get::<_, i64>(9)? == 1,
                            "must_change_password": r.get::<_, i64>(10)? == 1,
                        }))
                    },
                )?;
                // Only workspaces this device is approved for are offered for switching.
                let mut stmt = c.prepare(
                    "SELECT w.id, w.name, r.code, r.name, w.organisation_id
                     FROM workspace_member m
                     JOIN workspace w ON w.id = m.workspace_id AND w.deleted_at IS NULL
                     JOIN role r ON r.id = m.role_id
                     JOIN device_attachment a ON a.workspace_id = w.id AND a.user_id = m.user_id
                                              AND a.device_id = ?2 AND a.status = 'active'
                     WHERE m.user_id = ?1 AND m.status = 'active'
                     ORDER BY w.name",
                )?;
                let workspaces = stmt
                    .query_map(params![ctx.user_id, ctx.device_id], |r| {
                        Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
                                   "role_code": r.get::<_, String>(2)?, "role_name": r.get::<_, String>(3)?,
                                   "organisation_id": r.get::<_, String>(4)? }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok::<_, ApiError>(Json(json!({
                    "user": user,
                    "device_id": ctx.device_id,
                    "app_code_setup_required": restricted,
                    "workspaces": workspaces,
                })))
            })
        })
        .await
}
