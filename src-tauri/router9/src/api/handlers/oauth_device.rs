use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use std::time::Duration as StdDuration;
use url::Url;

use crate::api::middleware::AppState;
use crate::db::repos::connections::{ConnectionsRepo, ProviderConnection};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
pub(crate) const OPENCODE_CLIENT_ID: &str = "opencode-cli";
pub(crate) const OPENCODE_USER_AGENT: &str = "opencode/1.18.31";
pub(crate) const OPENCODE_REFRESH_LEAD_SECONDS: i64 = 5 * 60;
const DEFAULT_OPENCODE_SERVER: &str = "https://opencode.ai/console";
const NOUS_DEVICE_CODE_URL: &str = "https://portal.nousresearch.com/api/oauth/device/code";
const NOUS_TOKEN_URL: &str = "https://portal.nousresearch.com/api/oauth/token";
const NOUS_AGENT_KEY_URL: &str = "https://portal.nousresearch.com/api/oauth/agent-key";
const NOUS_CLIENT_ID: &str = "hermes-cli";
const NOUS_SCOPE: &str = "inference:invoke inference:mint_agent_key";

/// Providers whose upstream OAuth uses the authorization-code (browser) flow.
/// Device-code requests for them answer `400 Provider does not support device
/// code flow`, exactly like upstream `route.js`.
const NON_DEVICE_PROVIDERS: &[&str] = &[
    "claude",
    "codex",
    "chatgpt",
    "xai",
    "gemini-cli",
    "antigravity",
    "google-ai-plan",
    "iflow",
    "cursor",
    "cline",
    "clinepass",
    "gitlab",
    "kimchi",
    "trae",
    "windsurf",
    "zed",
];

/// Providers that do use the upstream RFC 8628 device-code flow but whose
/// provider-specific protocol has not been ported yet. They answer an honest
/// `501` instead of pretending the flow does not exist.
const UNPORTED_DEVICE_PROVIDERS: &[&str] = &[
    "github",
    "kiro",
    "kimi",
    "kimi-coding",
    "kilocode",
    "codebuddy-cn",
    "codebuddy-intl",
    "qoder",
    "qoder-cn",
    "grok-cli",
    "muse",
    "glm",
    "minimax-code",
    "minimax-code-global",
    "opendesign-go",
];

fn not_ported(provider: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": format!("OAuth device-code flow for provider {provider} is not yet ported to Krativex")
        })),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceHandler {
    OpencodeConsole,
    NousPortal,
}

pub fn device_handler(provider: &str) -> Option<DeviceHandler> {
    match provider {
        // Go and Zen bill through the same OpenCode Console account.
        "opencode-go" | "opencode-zen" => Some(DeviceHandler::OpencodeConsole),
        "nous" => Some(DeviceHandler::NousPortal),
        _ => None,
    }
}

/// OpenCode Console base URL. Defaults to the upstream public server; the
/// environment override exists so CI can drive the real HTTP flow against a
/// local mock without touching the production endpoint.
pub(crate) fn opencode_server() -> String {
    std::env::var("KROUTER_OPENCODE_CONSOLE_SERVER")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_OPENCODE_SERVER.to_string())
}

pub(crate) fn opencode_device_code_url(server: &str) -> String {
    format!("{server}/auth/device/code")
}

pub(crate) fn opencode_token_url(server: &str) -> String {
    format!("{server}/auth/device/token")
}

fn server_error(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": message.into() })),
    )
}

fn bad_request(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

/// Mirrors `new URL(value, server + "/")` from the upstream provider; values
/// that fail to resolve are returned unchanged, like the JS helper does.
fn absolute_url(value: Option<&str>, server: &str) -> Value {
    match value {
        None => Value::Null,
        Some("") => Value::String(String::new()),
        Some(value) => Url::parse(&format!("{server}/"))
            .ok()
            .and_then(|base| base.join(value).ok())
            .map(|url| Value::String(url.to_string()))
            .unwrap_or_else(|| Value::String(value.to_string())),
    }
}

fn js_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "undefined".to_string(),
        Some(Value::String(value)) => value.clone(),
        Some(other) => other.to_string(),
    }
}

fn pick_opencode_org(orgs: Option<&Value>, org_id: Option<&str>) -> Option<Value> {
    let list: Vec<Value> = orgs.and_then(Value::as_array).cloned().unwrap_or_default();
    if let Some(org_id) = org_id.filter(|value| !value.is_empty()) {
        return list
            .iter()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(org_id))
            .cloned();
    }
    let mut sorted = list;
    sorted.sort_by(|a, b| {
        js_string(a.get("name"))
            .cmp(&js_string(b.get("name")))
            .then_with(|| js_string(a.get("id")).cmp(&js_string(b.get("id"))))
    });
    sorted.into_iter().next()
}

fn js_truthy(value: Option<&Value>) -> Value {
    match value {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Bool(false)) => Value::Null,
        Some(Value::String(text)) if text.is_empty() => Value::Null,
        Some(Value::Number(number)) if number.as_f64() == Some(0.0) => Value::Null,
        Some(other) => other.clone(),
    }
}

fn pkce_verifier() -> String {
    let first = uuid::Uuid::new_v4();
    let second = uuid::Uuid::new_v4();
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(first.as_bytes());
    bytes[16..].copy_from_slice(second.as_bytes());
    URL_SAFE_NO_PAD.encode(bytes)
}

async fn opencode_request_device_code(client: &reqwest::Client) -> Result<Value, String> {
    let server = opencode_server();
    let response = client
        .post(opencode_device_code_url(&server))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", OPENCODE_USER_AGENT)
        .json(&json!({ "client_id": OPENCODE_CLIENT_ID, "supports_org_scope": true }))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let snippet: String = text.chars().take(200).collect();
        return Err(format!(
            "OpenCode device sign-in failed (HTTP {}): {}",
            status.as_u16(),
            snippet
        ));
    }
    let data: Value = response.json().await.unwrap_or(Value::Null);
    let Some(device_code) = data
        .get("device_code")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return Err("OpenCode device sign-in response is missing device_code".to_string());
    };
    let expires_in = data
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|value| *value != 0)
        .unwrap_or(600);
    let interval = data
        .get("interval")
        .and_then(Value::as_i64)
        .filter(|value| *value != 0)
        .unwrap_or(5);
    let verification_uri = data.get("verification_uri").and_then(Value::as_str);
    let verification_uri_complete = data
        .get("verification_uri_complete")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .or(verification_uri);
    Ok(json!({
        "device_code": device_code,
        "user_code": data.get("user_code").cloned().unwrap_or(Value::Null),
        "verification_uri": absolute_url(verification_uri, &server),
        "verification_uri_complete": absolute_url(verification_uri_complete, &server),
        "expires_in": expires_in,
        "interval": interval,
    }))
}

async fn console_get_json(
    client: &reqwest::Client,
    server: &str,
    access_token: &str,
    path: &str,
) -> Option<Value> {
    let response = client
        .get(format!("{server}{path}"))
        .bearer_auth(access_token)
        .header("Accept", "application/json")
        .header("User-Agent", OPENCODE_USER_AGENT)
        .timeout(StdDuration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<Value>().await.ok()
}

enum PollOutcome {
    Token(DeviceTokens),
    Pending {
        error: String,
        description: Option<String>,
    },
    Rejected {
        error: String,
        description: Option<String>,
        fatal: bool,
    },
}

/// Portal endpoints for Nous Research (`hermes-cli`). Defaults are the
/// upstream production URLs; `KROUTER_NOUS_PORTAL_BASE_URL` exists so CI can
/// drive the real HTTP flow against a local mock.
pub(crate) fn nous_portal_urls() -> (String, String, String) {
    let base = std::env::var("KROUTER_NOUS_PORTAL_BASE_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty());
    match base {
        Some(base) => (
            format!("{base}/api/oauth/device/code"),
            format!("{base}/api/oauth/token"),
            format!("{base}/api/oauth/agent-key"),
        ),
        None => (
            NOUS_DEVICE_CODE_URL.to_string(),
            NOUS_TOKEN_URL.to_string(),
            NOUS_AGENT_KEY_URL.to_string(),
        ),
    }
}

fn form_encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// `POST /api/oauth/agent-key` (JSON `{min_ttl_seconds: 7200}`). Returns the
/// truthy agent-key fields from the response, or `None` when the mint fails;
/// callers fall back to the OAuth access token, like upstream does.
pub(crate) async fn nous_mint_agent_key(
    client: &reqwest::Client,
    access_token: &str,
) -> Option<Map<String, Value>> {
    let (_, _, agent_key_url) = nous_portal_urls();
    let response = client
        .post(agent_key_url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .bearer_auth(access_token)
        .json(&json!({ "min_ttl_seconds": 7200 }))
        .timeout(StdDuration::from_secs(15))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let data: Value = response.json().await.ok()?;
    let mut out = Map::new();
    for (target, source) in [("api_key", "api_key"), ("key_id", "key_id"), ("expires_at", "expires_at")] {
        let value = js_truthy(data.get(source));
        if !value.is_null() {
            out.insert(target.to_string(), value);
        }
    }
    Some(out)
}

fn nous_map_tokens(data: &Map<String, Value>, agent: Option<&Map<String, Value>>) -> DeviceTokens {
    let access_token = data
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let refresh_token = data
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let expires_in = data.get("expires_in").and_then(Value::as_i64);
    let scope = data.get("scope").cloned().filter(|value| !value.is_null());
    let agent_key = agent
        .and_then(|map| map.get("api_key"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    // Upstream: apiKey = extra.agentKey || tokens.access_token (combined bearer auth).
    let api_key = Some(agent_key.unwrap_or_else(|| access_token.clone()));
    let mut provider_specific_data = Map::new();
    provider_specific_data.insert(
        "inferenceBaseUrl".to_string(),
        json!("https://inference-api.nousresearch.com/v1"),
    );
    if let Some(id) = agent.and_then(|map| map.get("key_id")) {
        provider_specific_data.insert("agentKeyId".to_string(), id.clone());
    }
    if let Some(expires_at) = agent.and_then(|map| map.get("expires_at")) {
        provider_specific_data.insert("agentKeyExpiresAt".to_string(), expires_at.clone());
    }
    DeviceTokens {
        access_token,
        refresh_token,
        expires_in,
        email: None,
        scope,
        api_key,
        provider_specific_data,
    }
}

async fn nous_request_device_code(client: &reqwest::Client) -> Result<Value, String> {
    let (device_code_url, _, _) = nous_portal_urls();
    let body = format!(
        "client_id={}&scope={}",
        form_encode(NOUS_CLIENT_ID),
        form_encode(NOUS_SCOPE)
    );
    let response = client
        .post(device_code_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(format!("Nous device code request failed: {text}"));
    }
    let data: Value = response.json().await.unwrap_or(Value::Null);
    let mut out = Map::new();
    for key in [
        "device_code",
        "user_code",
        "verification_uri",
        "verification_uri_complete",
        "expires_in",
        "interval",
    ] {
        if let Some(value) = data.get(key) {
            if !value.is_null() {
                out.insert(key.to_string(), value.clone());
            }
        }
    }
    if out.get("device_code").and_then(Value::as_str).is_none_or(str::is_empty) {
        return Err("Nous device code response is missing device_code".to_string());
    }
    Ok(Value::Object(out))
}

async fn nous_poll_token(client: &reqwest::Client, device_code: &str) -> PollOutcome {
    let (_, token_url, _) = nous_portal_urls();
    let body = format!(
        "grant_type={}&client_id={}&device_code={}",
        form_encode(DEVICE_GRANT),
        form_encode(NOUS_CLIENT_ID),
        form_encode(device_code)
    );
    let response = client
        .post(token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(body)
        .send()
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            return PollOutcome::Rejected {
                error: "poll_failed".to_string(),
                description: Some(error.to_string()),
                fatal: false,
            }
        }
    };
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let data: Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "error": "invalid_response", "error_description": text }));
    let token_error = data
        .get("error")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let pending = matches!(token_error, Some("authorization_pending") | Some("slow_down"));
    // Upstream: ok = response.ok || pending; Kimi/Nous return pending states
    // with error field (and possibly HTTP 200).
    if status.is_success() || pending {
        if let Some(access_token) = data
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        {
            let agent = nous_mint_agent_key(client, access_token).await;
            let obj = data.as_object().cloned().unwrap_or_default();
            return PollOutcome::Token(nous_map_tokens(&obj, agent.as_ref()));
        }
        let description = data
            .get("error_description")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| data.get("message").and_then(Value::as_str).map(str::to_owned));
        if pending {
            return PollOutcome::Pending {
                error: token_error.unwrap_or("authorization_pending").to_string(),
                description,
            };
        }
        return PollOutcome::Rejected {
            error: token_error.unwrap_or("no_access_token").to_string(),
            description: Some(description.unwrap_or_else(|| "No access token received".to_string())),
            fatal: false,
        };
    }
    let description = data
        .get("error_description")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| data.get("message").and_then(Value::as_str).map(str::to_owned));
    PollOutcome::Rejected {
        error: token_error
            .map(str::to_owned)
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16())),
        description,
        fatal: false,
    }
}

async fn opencode_poll_token(client: &reqwest::Client, device_code: &str) -> PollOutcome {
    let server = opencode_server();
    let response = client
        .post(opencode_token_url(&server))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", OPENCODE_USER_AGENT)
        .json(&json!({
            "grant_type": DEVICE_GRANT,
            "device_code": device_code,
            "client_id": OPENCODE_CLIENT_ID,
        }))
        .send()
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            return PollOutcome::Rejected {
                error: "poll_failed".to_string(),
                description: Some(error.to_string()),
                fatal: false,
            }
        }
    };
    let status = response.status();
    let data: Value = response.json().await.unwrap_or(Value::Null);
    let token_error = data
        .get("error")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    if !status.is_success() || token_error.is_some() {
        let error = token_error
            .map(str::to_owned)
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        let description = data
            .get("error_description")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| data.get("message").and_then(Value::as_str).map(str::to_owned));
        if error == "authorization_pending" || error == "slow_down" {
            return PollOutcome::Pending { error, description };
        }
        return PollOutcome::Rejected {
            error,
            description,
            fatal: false,
        };
    }
    let Some(access_token) = data
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return PollOutcome::Rejected {
            error: "no_access_token".to_string(),
            description: Some("No access token received".to_string()),
            fatal: false,
        };
    };
    // Identity and workspace only enrich the label and the Go usage header; a
    // failure here must not discard an otherwise valid sign-in.
    let (user, orgs) = tokio::join!(
        console_get_json(client, &server, access_token, "/api/user"),
        console_get_json(client, &server, access_token, "/api/orgs"),
    );
    let org = pick_opencode_org(orgs.as_ref(), data.get("org_id").and_then(Value::as_str));
    let mut enriched: Map<String, Value> = data.as_object().cloned().unwrap_or_default();
    enriched.insert("_server".to_string(), json!(server));
    enriched.insert(
        "_userEmail".to_string(),
        js_truthy(user.as_ref().and_then(|value| value.get("email"))),
    );
    enriched.insert(
        "_accountId".to_string(),
        js_truthy(user.as_ref().and_then(|value| value.get("id"))),
    );
    enriched.insert(
        "_orgId".to_string(),
        js_truthy(org.as_ref().and_then(|value| value.get("id"))),
    );
    enriched.insert(
        "_orgName".to_string(),
        js_truthy(org.as_ref().and_then(|value| value.get("name"))),
    );
    PollOutcome::Token(opencode_map_tokens(&enriched))
}

struct DeviceTokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    email: Option<String>,
    scope: Option<Value>,
    api_key: Option<String>,
    provider_specific_data: Map<String, Value>,
}

fn opencode_map_tokens(data: &Map<String, Value>) -> DeviceTokens {
    let access_token = data
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let refresh_token = data
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let expires_in = data.get("expires_in").and_then(Value::as_i64);
    let email = data
        .get("_userEmail")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let mut provider_specific_data = Map::new();
    provider_specific_data.insert("authMethod".to_string(), json!("oauth"));
    provider_specific_data.insert(
        "server".to_string(),
        data.get("_server").cloned().unwrap_or(Value::Null),
    );
    for (target, source) in [
        ("accountId", "_accountId"),
        ("orgId", "_orgId"),
        ("orgName", "_orgName"),
    ] {
        let value = data.get(source).cloned().unwrap_or(Value::Null);
        if !value.is_null() {
            provider_specific_data.insert(target.to_string(), value);
        }
    }
    DeviceTokens {
        access_token,
        refresh_token,
        expires_in,
        email,
        scope: None,
        api_key: None,
        provider_specific_data,
    }
}

fn apply_tokens(
    conn: &rusqlite::Connection,
    existing: &ProviderConnection,
    updates: &Map<String, Value>,
    tokens: &DeviceTokens,
    now: chrono::DateTime<Utc>,
) -> rusqlite::Result<ProviderConnection> {
    let mut updated = existing.clone();
    let mut data = existing.data.as_object().cloned().unwrap_or_default();
    for (key, value) in updates {
        data.insert(key.clone(), value.clone());
    }
    let mut specific = existing
        .data
        .get("providerSpecificData")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (key, value) in &tokens.provider_specific_data {
        specific.insert(key.clone(), value.clone());
    }
    data.insert("providerSpecificData".to_string(), Value::Object(specific));
    updated.data = Value::Object(data);
    if let Some(email) = tokens.email.as_ref().filter(|value| !value.is_empty()) {
        updated.email = Some(email.clone());
    }
    updated.updated_at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    ConnectionsRepo::upsert(conn, &updated)?;
    Ok(updated)
}

fn save_oauth_connection(
    state: &AppState,
    provider: &str,
    tokens: &DeviceTokens,
    reconnect_connection_id: Option<&str>,
) -> Result<(String, String), (StatusCode, Json<Value>)> {
    let conn = state
        .engine
        .pool
        .get()
        .map_err(|error| server_error(error.to_string()))?;
    let now = Utc::now();
    let expires_at = tokens
        .expires_in
        .filter(|seconds| *seconds != 0)
        .map(|seconds| (now + Duration::seconds(seconds)).to_rfc3339_opts(SecondsFormat::Millis, true));
    let mut updates = Map::new();
    updates.insert("accessToken".to_string(), json!(tokens.access_token));
    updates.insert(
        "expiresAt".to_string(),
        expires_at.map(Value::String).unwrap_or(Value::Null),
    );
    updates.insert("testStatus".to_string(), json!("active"));
    if let Some(refresh) = &tokens.refresh_token {
        updates.insert("refreshToken".to_string(), json!(refresh));
    }
    if let Some(expires_in) = tokens.expires_in {
        updates.insert("expiresIn".to_string(), json!(expires_in));
    }
    if let Some(scope) = &tokens.scope {
        updates.insert("scope".to_string(), scope.clone());
    }
    if let Some(api_key) = &tokens.api_key {
        updates.insert("apiKey".to_string(), json!(api_key));
        updates.insert("agentKey".to_string(), json!(api_key));
    }

    if let Some(reconnect_id) = reconnect_connection_id {
        let existing = ConnectionsRepo::get_by_id(&conn, reconnect_id)
            .map_err(|error| server_error(error.to_string()))?
            .filter(|item| item.provider == provider);
        let Some(existing) = existing else {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Connection to reconnect not found for this provider" })),
            ));
        };
        let saved = apply_tokens(&conn, &existing, &updates, tokens, now)
            .map_err(|error| server_error(error.to_string()))?;
        return Ok((saved.id, saved.provider));
    }

    let existing_list = ConnectionsRepo::list_by_provider(&conn, provider)
        .map_err(|error| server_error(error.to_string()))?;
    if let Some(email) = tokens.email.as_deref().filter(|value| !value.is_empty()) {
        if let Some(existing) = existing_list
            .iter()
            .find(|item| item.auth_type == "oauth" && item.email.as_deref() == Some(email))
        {
            let saved = apply_tokens(&conn, existing, &updates, tokens, now)
                .map_err(|error| server_error(error.to_string()))?;
            return Ok((saved.id, saved.provider));
        }
    }

    let priority = existing_list
        .iter()
        .filter_map(|item| item.priority)
        .max()
        .unwrap_or(0)
        + 1;
    let name = tokens
        .email
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("Account {}", existing_list.len() + 1));
    let mut data = updates;
    data.insert(
        "providerSpecificData".to_string(),
        Value::Object(tokens.provider_specific_data.clone()),
    );
    let connection = ProviderConnection {
        id: uuid::Uuid::new_v4().to_string(),
        provider: provider.to_string(),
        auth_type: "oauth".to_string(),
        name: Some(name),
        email: tokens.email.clone(),
        priority: Some(priority),
        is_active: true,
        data: Value::Object(data),
        created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
        updated_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    ConnectionsRepo::upsert(&conn, &connection).map_err(|error| server_error(error.to_string()))?;
    Ok((connection.id, connection.provider))
}

pub async fn device_code(Path(provider): Path<String>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if device_handler(&provider).is_none() {
        return Err(if UNPORTED_DEVICE_PROVIDERS.contains(&provider.as_str()) {
            not_ported(&provider)
        } else if NON_DEVICE_PROVIDERS.contains(&provider.as_str()) {
            bad_request("Provider does not support device code flow")
        } else {
            server_error(format!("Unknown provider: {provider}"))
        });
    }
    let client = reqwest::Client::builder()
        .timeout(StdDuration::from_secs(20))
        .build()
        .map_err(|error| server_error(error.to_string()))?;
    let mut data = match device_handler(&provider) {
        Some(DeviceHandler::OpencodeConsole) => opencode_request_device_code(&client)
            .await
            .map_err(server_error)?,
        Some(DeviceHandler::NousPortal) => nous_request_device_code(&client)
            .await
            .map_err(server_error)?,
        None => return Err(server_error(format!("Unknown provider: {provider}"))),
    };
    if data.get("codeVerifier").is_none() {
        data["codeVerifier"] = json!(pkce_verifier());
    }
    Ok(Json(data))
}

pub async fn poll(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let body = match payload {
        Ok(Json(value)) => value,
        Err(_) => return Err(bad_request("Invalid or empty request body")),
    };
    let Some(device_code) = body
        .get("deviceCode")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return Err(bad_request("Missing device code"));
    };
    let Some(handler) = device_handler(&provider) else {
        return Err(if UNPORTED_DEVICE_PROVIDERS.contains(&provider.as_str()) {
            not_ported(&provider)
        } else if NON_DEVICE_PROVIDERS.contains(&provider.as_str()) {
            server_error(format!("Provider {provider} does not support device code flow"))
        } else {
            server_error(format!("Unknown provider: {provider}"))
        });
    };
    let client = reqwest::Client::builder()
        .timeout(StdDuration::from_secs(20))
        .build()
        .map_err(|error| server_error(error.to_string()))?;
    let outcome = match handler {
        DeviceHandler::OpencodeConsole => opencode_poll_token(&client, device_code).await,
        DeviceHandler::NousPortal => nous_poll_token(&client, device_code).await,
    };
    match outcome {
        PollOutcome::Token(tokens) => {
            let reconnect = body
                .get("reconnectConnectionId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty());
            let (id, provider_id) = save_oauth_connection(&state, &provider, &tokens, reconnect)?;
            Ok(Json(json!({
                "success": true,
                "connection": { "id": id, "provider": provider_id },
            })))
        }
        PollOutcome::Pending { error, description } => Ok(Json(json!({
            "success": false,
            "error": error,
            "errorDescription": description,
            "pending": true,
        }))),
        PollOutcome::Rejected { error, description, fatal } => {
            let pending = error == "authorization_pending" || error == "slow_down";
            let mut response = json!({
                "success": false,
                "error": error,
                "errorDescription": description,
                "pending": pending,
            });
            if fatal {
                response["fatal"] = json!(true);
            }
            Ok(Json(response))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_and_nous_device_providers_are_registered() {
        assert_eq!(device_handler("nous"), Some(DeviceHandler::NousPortal));
        assert_eq!(device_handler("opencode-go"), Some(DeviceHandler::OpencodeConsole));
        assert_eq!(device_handler("opencode-zen"), Some(DeviceHandler::OpencodeConsole));
        assert_eq!(device_handler("github"), None);
        assert_eq!(device_handler("opencode"), None);
        assert_eq!(
            opencode_device_code_url("https://opencode.ai/console"),
            "https://opencode.ai/console/auth/device/code"
        );
        assert_eq!(
            opencode_token_url("https://opencode.ai/console"),
            "https://opencode.ai/console/auth/device/token"
        );
    }

    #[test]
    fn verification_urls_resolve_against_the_console_server() {
        assert_eq!(
            absolute_url(Some("/console/device?code=ABCD"), "https://opencode.ai/console"),
            json!("https://opencode.ai/console/device?code=ABCD")
        );
        assert_eq!(
            absolute_url(Some("https://example.test/verify?code=ABCD"), "https://opencode.ai/console"),
            json!("https://example.test/verify?code=ABCD")
        );
        assert_eq!(absolute_url(Some(""), "https://opencode.ai/console"), json!(""));
        assert_eq!(absolute_url(None, "https://opencode.ai/console"), Value::Null);
    }

    #[test]
    fn org_selection_uses_explicit_id_or_name_then_id_sort() {
        let orgs = json!([
            { "id": "org-b", "name": "Beta" },
            { "id": "org-c", "name": "Alpha" },
            { "id": "org-a", "name": "Alpha" },
        ]);
        assert_eq!(pick_opencode_org(Some(&orgs), None).unwrap()["id"], "org-a");
        assert_eq!(pick_opencode_org(Some(&orgs), Some("org-b")).unwrap()["id"], "org-b");
        assert!(pick_opencode_org(Some(&orgs), Some("missing")).is_none());
        assert!(pick_opencode_org(Some(&json!([])), None).is_none());
        assert!(pick_opencode_org(None, None).is_none());
    }

    #[test]
    fn opencode_tokens_map_to_connection_fields() {
        let data = json!({
            "access_token": "at",
            "refresh_token": "rt",
            "expires_in": 3600,
            "_server": "https://opencode.ai/console",
            "_userEmail": "u@example.test",
            "_accountId": "usr_1",
            "_orgId": "org_1",
            "_orgName": "Org One",
        });
        let mapped = opencode_map_tokens(data.as_object().unwrap());
        assert_eq!(mapped.access_token, "at");
        assert_eq!(mapped.refresh_token.as_deref(), Some("rt"));
        assert_eq!(mapped.expires_in, Some(3600));
        assert!(mapped.api_key.is_none());
        assert!(mapped.scope.is_none());
        assert_eq!(mapped.email.as_deref(), Some("u@example.test"));
        assert_eq!(mapped.provider_specific_data["authMethod"], "oauth");
        assert_eq!(mapped.provider_specific_data["server"], "https://opencode.ai/console");
        assert_eq!(mapped.provider_specific_data["accountId"], "usr_1");
        assert_eq!(mapped.provider_specific_data["orgId"], "org_1");
        assert_eq!(mapped.provider_specific_data["orgName"], "Org One");
    }

    #[test]
    fn opencode_tokens_without_identity_or_org_keep_only_required_specific_data() {
        let data = json!({
            "access_token": "at",
            "_server": "https://opencode.ai/console",
            "_userEmail": null,
            "_accountId": null,
            "_orgId": null,
            "_orgName": null,
        });
        let mapped = opencode_map_tokens(data.as_object().unwrap());
        assert!(mapped.refresh_token.is_none());
        assert!(mapped.email.is_none());
        assert_eq!(mapped.provider_specific_data.len(), 2);
        assert_eq!(mapped.provider_specific_data["server"], "https://opencode.ai/console");
    }

    #[test]
    fn nous_tokens_map_agent_key_scope_and_refresh_metadata() {
        let data = json!({
            "access_token": "oauth-access",
            "refresh_token": "oauth-refresh",
            "expires_in": 3600,
            "scope": "inference:invoke inference:mint_agent_key",
        });
        let agent = json!({
            "api_key": "agent-secret",
            "key_id": "key-1",
            "expires_at": "2099-01-01T00:00:00.000Z",
        });
        let mapped = nous_map_tokens(data.as_object().unwrap(), agent.as_object());
        assert_eq!(mapped.access_token, "oauth-access");
        assert_eq!(mapped.refresh_token.as_deref(), Some("oauth-refresh"));
        assert_eq!(mapped.api_key.as_deref(), Some("agent-secret"));
        assert_eq!(mapped.scope, data.get("scope").cloned());
        assert_eq!(mapped.provider_specific_data["agentKeyId"], "key-1");
        assert_eq!(mapped.provider_specific_data["agentKeyExpiresAt"], "2099-01-01T00:00:00.000Z");
        assert_eq!(mapped.provider_specific_data["inferenceBaseUrl"], "https://inference-api.nousresearch.com/v1");
    }

    #[test]
    fn nous_without_agent_key_falls_back_to_access_token() {
        let data = json!({ "access_token": "oauth-access" });
        let mapped = nous_map_tokens(data.as_object().unwrap(), None);
        assert_eq!(mapped.api_key.as_deref(), Some("oauth-access"));
        assert!(mapped.provider_specific_data.get("agentKeyId").is_none());
    }

    #[test]
    fn pkce_verifier_is_43_char_base64url() {
        let verifier = pkce_verifier();
        assert_eq!(verifier.len(), 43);
        assert!(verifier
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'));
    }
}
