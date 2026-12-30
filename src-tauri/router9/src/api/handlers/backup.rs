//! Handler `/api/settings/database`: ekspor/impor backup JSON 9Router.
//! Upstream (Next.js) punya `app/api/settings/database/route.js`; versi Rust
//! ini hanya untuk dashboard lokal yang di-serve router9.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};

use crate::api::middleware::AppState;
use crate::db::repos::backup::{export_backup, import_backup};

pub async fn export_database(
    State(state): State<AppState>,
) -> Result<impl IntoResponse, (StatusCode, Json<Value>)> {
    let conn = state
        .engine
        .pool
        .get()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))))?;
    let payload = export_backup(&conn)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))))?;
    Ok(Json(payload))
}

/// Body sama dengan upload dashboard: `{ ...payload, password }`. `password`
/// diteruskan ke `importDb` upstream; di sini field itu diabaikan.
pub async fn import_database(
    State(state): State<AppState>,
    Json(mut payload): Json<Value>,
) -> Result<impl IntoResponse, (StatusCode, Json<Value>)> {
    if let Value::Object(map) = &mut payload {
        map.remove("password");
    }
    let conn = state
        .engine
        .pool
        .get()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))))?;
    let report = import_backup(&conn, &payload)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    // Tetap jaga gateway lokal bebas login (sama seperti ensure_local_settings).
    let _ = crate::db::repos::backup::ensure_local_settings_compat(&conn);
    Ok(Json(json!({ "success": true, "report": report })))
}
