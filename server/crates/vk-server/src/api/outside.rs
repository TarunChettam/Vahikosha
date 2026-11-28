//! Reaching the office from outside: device certificates and the relay settings.

use axum::Json;
use axum::extract::State;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use vk_store::clock::now_ms;

use super::device_event;
use crate::auth::FullAuth;
use crate::devca::RENEW_BEFORE_MS;
use crate::error::{ApiError, ApiResult};
use crate::relay::{RelaySettings, phone_url, save_settings, validate};
use crate::state::AppState;
use crate::ws::WsCtx;

fn outside(state: &AppState) -> Value {
    let s = state.0.relay_settings.borrow().clone();
    match (s.filter(|s| s.enabled), state.0.cert_fingerprint.as_deref()) {
        (Some(s), Some(fp)) => json!({ "url": phone_url(&s, fp) }),
        _ => Value::Null,
    }
}

/// POST /devices/me/certificate: this device's certificate for coming in from outside.
/// Returns the current one, or issues a new one when there is none or it ends within 60 days.
pub async fn my_certificate(
    State(state): State<AppState>,
    FullAuth(auth): FullAuth,
) -> ApiResult<Json<Value>> {
    let relay = outside(&state);
    state
        .db(move |s| {
            let ca = s.device_ca()?;
            s.store.write(|tx| {
                let now = now_ms();
                let current: Option<(Vec<u8>, i64)> = tx
                    .query_row(
                        "SELECT cert_der, expires_at FROM device_cert
                         WHERE device_id = ?1 AND revoked_at IS NULL AND expires_at > ?2
                         ORDER BY expires_at DESC LIMIT 1",
                        params![auth.device_id, now + RENEW_BEFORE_MS],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let (der, expires_at, issued) = match current {
                    Some((der, exp)) => (der, exp, false),
                    None => {
                        let pk: Vec<u8> = tx.query_row(
                            "SELECT public_key FROM device WHERE id = ?1",
                            [&auth.device_id],
                            |r| r.get(0),
                        )?;
                        let c = ca.issue(&auth.device_id, &pk, now)?;
                        tx.execute(
                            "INSERT INTO device_cert (serial, device_id, cert_sha256, cert_der, issued_at, expires_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![c.serial, auth.device_id, c.sha256, c.der, now, c.expires_at],
                        )?;
                        device_event(
                            tx,
                            &auth.device_id,
                            None,
                            "certificate_issued",
                            Some(&auth.user_id),
                            json!({ "serial": c.serial, "expires_at": c.expires_at }),
                        )?;
                        (c.der, c.expires_at, true)
                    }
                };
                Ok(Json(json!({
                    "certificate_pem": der_to_pem(&der),
                    "ca_pem": ca.cert_pem,
                    "expires_at": expires_at,
                    "renew_after": expires_at - RENEW_BEFORE_MS,
                    "issued_now": issued,
                    "outside": relay,
                })))
            })
        })
        .await
}

fn der_to_pem(der: &[u8]) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).expect("base64 is ascii"));
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// GET /w/{ws}/relay: the outside-access settings and whether the office is connected now.
pub async fn get_relay(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("devices", "view")?;
    let settings = state.0.relay_settings.borrow().clone();
    let status = state.0.relay_status.lock().unwrap().clone();
    Ok(Json(json!({
        "settings": settings,
        "status": status,
        "outside": outside(&state),
    })))
}

/// PUT /w/{ws}/relay: save outside-access settings (Owner or Admin: devices.manage).
pub async fn put_relay(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(s): Json<RelaySettings>,
) -> ApiResult<Json<Value>> {
    ctx.require("devices", "manage")?;
    let s = RelaySettings {
        office_address: s.office_address.trim().to_ascii_lowercase(),
        server_name: s.server_name.trim().to_ascii_lowercase(),
        phone_host: s.phone_host.trim().trim_matches('.').to_ascii_lowercase(),
        ..s
    };
    validate(&s).map_err(ApiError::BadRequest)?;
    let saved = s.clone();
    state
        .db(move |st| {
            save_settings(&st.data_dir, &saved)
                .map_err(|e| ApiError::Internal(format!("could not save relay settings: {e}")))?;
            st.store.write(|tx| {
                ctx.audit(
                    tx,
                    "relay.settings_changed",
                    "server",
                    None,
                    json!({ "enabled": saved.enabled, "office_address": saved.office_address, "phone_host": saved.phone_host }),
                )
            })
        })
        .await?;
    state.0.relay_settings.send_replace(Some(s.clone()));
    Ok(Json(json!({ "settings": s, "outside": outside(&state) })))
}
