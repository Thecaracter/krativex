//! Import backup JSON dari dashboard 9Router (`GET /api/settings/database`,
//! file `9router-backup-*.json`).
//!
//! Format: `{ settings, providerConnections, providerNodes, proxyPools, apiKeys,
//! combos, modelAliases, customModels, mitmAlias, pricing }`. Semantik sama
//! dengan `importDb()` upstream: ganti semua tabel domain dalam satu transaksi.

use rusqlite::{params, Connection};
use serde_json::{json, Value};

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct JsonImportReport {
    pub providers: usize,
    pub providers_adapted: usize,
    pub combos: Vec<String>,
    pub models: Vec<String>,
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str()).filter(|x| !x.is_empty())
}

fn str_or(v: &Value, key: &str, default: &str) -> String {
    s(v, key).map(str::to_string).unwrap_or_else(|| default.to_string())
}

fn opt_str(v: &Value, key: &str) -> Option<String> {
    s(v, key).map(str::to_string)
}

fn json_text(v: &Value, default: Value) -> String {
    let v = if v.is_null() { default } else { v.clone() };
    serde_json::to_string(&v).unwrap_or_else(|_| "null".into())
}

fn arr<'a>(payload: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    match payload.get(key) {
        None | Some(Value::Null) => static_empty(),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(format!("`{}` harus berupa array", key)),
    }
}

fn static_empty<'a>() -> Result<&'a Vec<Value>, String> {
    use std::sync::OnceLock;
    static EMPTY: OnceLock<Vec<Value>> = OnceLock::new();
    Ok(EMPTY.get_or_init(Vec::new))
}

fn obj<'a>(payload: &'a Value, key: &str) -> Result<&'a serde_json::Map<String, Value>, String> {
    use std::sync::OnceLock;
    static EMPTY: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    match payload.get(key) {
        None | Some(Value::Null) => Ok(EMPTY.get_or_init(serde_json::Map::new)),
        Some(Value::Object(m)) => Ok(m),
        Some(_) => Err(format!("`{}` harus berupa object", key)),
    }
}

/// Helper: apakah payload terlihat seperti backup 9Router.
fn looks_like_backup(payload: &Value) -> bool {
    const KEYS: [&str; 10] = [
        "settings",
        "providerConnections",
        "providerNodes",
        "proxyPools",
        "apiKeys",
        "combos",
        "modelAliases",
        "customModels",
        "mitmAlias",
        "pricing",
    ];
    payload.is_object() && KEYS.iter().any(|k| payload.get(*k).is_some())
}

/// Jika `provider` berbentuk `openai-compatible-chat-<uuid>` dengan prefix +
/// baseUrl di providerSpecificData, ubah ke konvensi router9 (prefix sebagai
/// provider id, baseUrl di level atas), sama seperti import data.sqlite.
fn adapt_connection(provider: &str, obj: &mut serde_json::Map<String, Value>) -> Option<String> {
    if !provider.starts_with("openai-compatible-chat") {
        return None;
    }
    // `providerSpecificData` sudah di-clone (owned), jadi nilai &str dari sini
    // tidak meminjam `obj` dan tidak bentrok dengan `obj.insert`/`get_mut`.
    let psd = obj.get("providerSpecificData")?.clone();
    let prefix = psd.get("prefix").and_then(|p| p.as_str()).unwrap_or("");
    let base_url = psd.get("baseUrl").and_then(|b| b.as_str()).unwrap_or("");
    if prefix.is_empty() || base_url.is_empty() {
        return None;
    }
    let prefix = prefix.to_string();
    let base_url = base_url.to_string();
    obj.insert("baseUrl".into(), json!(base_url));
    if let Some(p) = obj.get_mut("providerSpecificData").and_then(|x| x.as_object_mut()) {
        p.remove("connectionProxyEnabled");
        p.remove("connectionProxyUrl");
        p.remove("connectionNoProxy");
    }
    Some(prefix)
}

/// Terapkan payload backup JSON ke koneksi SQLite (sudah dimigrasi).
/// Gagal di tengah = rollback penuh.
pub fn import_backup(conn: &Connection, payload: &Value) -> Result<JsonImportReport, String> {
    if !payload.is_object() || !looks_like_backup(payload) {
        return Err(
            "Bukan file backup JSON 9Router (tidak ada settings/providerConnections/combos dst.)"
                .into(),
        );
    }
    // 9Router POST /api/settings/database menyertakan `password` yang sudah
    // di-strip upstream; abaikan saja supaya file backup yang disimpan apa
    // adanya tetap bisa diimpor.

    let now = now_iso();
    let connections = arr(payload, "providerConnections")?;
    let nodes = arr(payload, "providerNodes")?;
    let pools = arr(payload, "proxyPools")?;
    let keys = arr(payload, "apiKeys")?;
    let combos = arr(payload, "combos")?;
    let aliases = obj(payload, "modelAliases")?;
    let custom = arr(payload, "customModels")?;
    let mitm = obj(payload, "mitmAlias")?;
    let pricing = obj(payload, "pricing")?;

    // Validasi ringan sebelum transaksi.
    for (i, c) in connections.iter().enumerate() {
        if s(c, "id").is_none() || s(c, "provider").is_none() {
            return Err(format!("providerConnections[{}]: id/provider wajib ada", i));
        }
    }
    for (i, c) in combos.iter().enumerate() {
        if s(c, "id").is_none() || s(c, "name").is_none() {
            return Err(format!("combos[{}]: id/name wajib ada", i));
        }
    }

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;

    tx.execute_batch(
        "DELETE FROM settings;
         DELETE FROM providerConnections;
         DELETE FROM providerNodes;
         DELETE FROM proxyPools;
         DELETE FROM apiKeys;
         DELETE FROM combos;
         DELETE FROM kv WHERE scope IN ('modelAliases', 'customModels', 'mitmAlias', 'pricing', 'providerModels');",
    )
    .map_err(|e| e.to_string())?;

    // Settings
    if let Some(st) = payload.get("settings").filter(|v| v.is_object()) {
        tx.execute(
            "INSERT INTO settings (id, data) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            params![st.to_string()],
        )
        .map_err(|e| e.to_string())?;
    }

    // Provider connections
    let mut adapted = 0usize;
    let mut models: Vec<String> = Vec::new();
    let mut seen_models = std::collections::BTreeSet::new();
    for (i, c) in connections.iter().enumerate() {
        let mut rest = match c.as_object() {
            Some(m) => m.clone(),
            None => return Err(format!("providerConnections[{}] bukan object", i)),
        };
        let mut provider = s(c, "provider").unwrap().to_string();
        for k in ["id", "provider", "authType", "name", "email", "priority", "isActive", "createdAt", "updatedAt"] {
            rest.remove(k);
        }
        if let Some(prefix) = adapt_connection(&provider, &mut rest) {
            provider = prefix;
            adapted += 1;
        }
        let is_active = c.get("isActive").and_then(|v| v.as_bool()).unwrap_or(true);
        tx.execute(
            "INSERT OR REPLACE INTO providerConnections
             (id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                s(c, "id").unwrap(),
                provider,
                str_or(c, "authType", "oauth"),
                opt_str(c, "name"),
                opt_str(c, "email"),
                c.get("priority").and_then(|v| v.as_i64()),
                if is_active { 1 } else { 0 },
                Value::Object(rest).to_string(),
                str_or(c, "createdAt", &now),
                str_or(c, "updatedAt", &now),
            ],
        )
        .map_err(|e| e.to_string())?;
        if is_active {
            // Model yang tersimpan di connection -> sama dengan respons
            // GET /api/providers/{id}/models (array string atau object {id,name}).
            if let Some(list) = c.get("models").and_then(|v| v.as_array()) {
                for m in list {
                    let id = m
                        .as_str()
                        .or_else(|| m.get("id").and_then(|x| x.as_str()))
                        .map(str::to_string);
                    if let Some(id) = id {
                        if seen_models.insert(format!("{}/{}", provider, id)) {
                            models.push(format!("{}/{}", provider, id));
                        }
                    }
                }
            }
        }
    }

    // Provider nodes
    for (i, n) in nodes.iter().enumerate() {
        let mut rest = match n.as_object() {
            Some(m) => m.clone(),
            None => return Err(format!("providerNodes[{}] bukan object", i)),
        };
        if s(n, "id").is_none() {
            return Err(format!("providerNodes[{}]: id wajib ada", i));
        }
        for k in ["id", "type", "name", "createdAt", "updatedAt"] {
            rest.remove(k);
        }
        tx.execute(
            "INSERT OR REPLACE INTO providerNodes (id, type, name, data, createdAt, updatedAt)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                s(n, "id").unwrap(),
                opt_str(n, "type"),
                opt_str(n, "name"),
                Value::Object(rest).to_string(),
                str_or(n, "createdAt", &now),
                str_or(n, "updatedAt", &now),
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    // Proxy pools
    for (i, p) in pools.iter().enumerate() {
        let mut rest = match p.as_object() {
            Some(m) => m.clone(),
            None => return Err(format!("proxyPools[{}] bukan object", i)),
        };
        if s(p, "id").is_none() {
            return Err(format!("proxyPools[{}]: id wajib ada", i));
        }
        for k in ["id", "isActive", "testStatus", "createdAt", "updatedAt"] {
            rest.remove(k);
        }
        let active = p.get("isActive").and_then(|v| v.as_bool()).unwrap_or(true);
        tx.execute(
            "INSERT OR REPLACE INTO proxyPools (id, isActive, testStatus, data, createdAt, updatedAt)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                s(p, "id").unwrap(),
                if active { 1 } else { 0 },
                str_or(p, "testStatus", "unknown"),
                Value::Object(rest).to_string(),
                str_or(p, "createdAt", &now),
                str_or(p, "updatedAt", &now),
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    // API keys
    for (i, k) in keys.iter().enumerate() {
        if s(k, "id").is_none() || s(k, "key").is_none() {
            return Err(format!("apiKeys[{}]: id/key wajib ada", i));
        }
        let (restricted, allow): (i64, Option<String>) = match k.get("access") {
            None | Some(Value::Null) => (0, None),
            Some(a) => {
                let restricted = if a.get("restricted").and_then(|v| v.as_bool()).unwrap_or(false) {
                    1
                } else {
                    0
                };
                let allow = if restricted == 1 {
                    Some(match a.get("allow") {
                        Some(Value::Null) | None => "[]".into(),
                        Some(Value::Array(_)) => json_text(a.get("allow").unwrap(), json!([])),
                        Some(Value::String(x)) => x.clone(),
                        Some(_) => return Err(format!("apiKeys[{}].access.allow tidak valid", i)),
                    })
                } else {
                    None
                };
                (restricted, allow)
            }
        };
        let active = k.get("isActive").and_then(|v| v.as_bool()).unwrap_or(true);
        tx.execute(
            "INSERT OR REPLACE INTO apiKeys (id, key, name, machineId, isActive, createdAt, accessRestricted, accessAllow)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                s(k, "id").unwrap(),
                s(k, "key").unwrap(),
                opt_str(k, "name"),
                opt_str(k, "machineId"),
                if active { 1 } else { 0 },
                str_or(k, "createdAt", &now),
                restricted,
                allow,
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    // Combos
    let mut combo_names = Vec::new();
    for (i, c) in combos.iter().enumerate() {
        let name = s(c, "name").unwrap();
        let models_json = json_text(c.get("models").unwrap_or(&Value::Null), json!([]));
        tx.execute(
            "INSERT OR REPLACE INTO combos (id, name, kind, models, createdAt, updatedAt)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                s(c, "id").unwrap(),
                name,
                opt_str(c, "kind"),
                models_json,
                str_or(c, "createdAt", &now),
                str_or(c, "updatedAt", &now),
            ],
        )
        .map_err(|e| e.to_string())?;
        combo_names.push(name.to_string());
    }
    combo_names.sort();

    // KV scopes
    for (k, v) in aliases {
        tx.execute(
            "INSERT OR REPLACE INTO kv (scope, key, value) VALUES ('modelAliases', ?1, ?2)",
            params![k, v.to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    for (i, m) in custom.iter().enumerate() {
        let provider_alias = s(m, "providerAlias").ok_or_else(|| format!("customModels[{}]: providerAlias wajib ada", i))?;
        let id = s(m, "id").ok_or_else(|| format!("customModels[{}]: id wajib ada", i))?;
        let key = format!("{}|{}|{}", provider_alias, id, str_or(m, "type", "llm"));
        tx.execute(
            "INSERT OR REPLACE INTO kv (scope, key, value) VALUES ('customModels', ?1, ?2)",
            params![key, m.to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    for (tool, mappings) in mitm {
        let text = if mappings.is_null() { json!({}).to_string() } else { mappings.to_string() };
        tx.execute(
            "INSERT OR REPLACE INTO kv (scope, key, value) VALUES ('mitmAlias', ?1, ?2)",
            params![tool, text],
        )
        .map_err(|e| e.to_string())?;
    }
    for (provider, p) in pricing {
        let text = if p.is_null() { json!({}).to_string() } else { p.to_string() };
        tx.execute(
            "INSERT OR REPLACE INTO kv (scope, key, value) VALUES ('pricing', ?1, ?2)",
            params![provider, text],
        )
        .map_err(|e| e.to_string())?;
    }

    tx.commit().map_err(|e| e.to_string())?;

    Ok(JsonImportReport {
        providers: connections.len(),
        providers_adapted: adapted,
        combos: combo_names,
        models,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        conn
    }

    #[test]
    fn rejects_non_backup() {
        let conn = mem();
        assert!(import_backup(&conn, &json!({ "hello": 1 })).is_err());
        assert!(import_backup(&conn, &json!([1, 2])).is_err());
        assert!(import_backup(&conn, &json!({ "providerConnections": "x" })).is_err());
    }

    #[test]
    fn imports_full_backup_and_rolls_back_on_error() {
        let conn = mem();
        let payload = json!({
            "settings": { "port": 20128, "comboStrategy": "fallback" },
            "providerConnections": [
                { "id": "c1", "provider": "openai", "authType": "apikey", "name": "tok", "isActive": true, "priority": 1, "apiKey": "sk-1", "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z" },
                { "id": "c2", "provider": "openai-compatible-chat-uuid", "authType": "apikey", "isActive": true, "providerSpecificData": { "prefix": "myprov", "baseUrl": "http://x/v1", "connectionProxyEnabled": true }, "apiKey": "k2" },
                { "id": "c3", "provider": "anthropic", "authType": "apikey", "isActive": false, "apiKey": "k3" }
            ],
            "providerNodes": [{ "id": "n1", "type": "openai-compatible", "name": "Node", "baseUrl": "http://n" }],
            "proxyPools": [{ "id": "p1", "isActive": true, "proxyUrl": "http://p", "testStatus": "ok" }],
            "apiKeys": [{ "id": "k1", "key": "sk-9r", "name": "client", "isActive": true, "access": { "restricted": true, "allow": ["a"] } }],
            "combos": [{ "id": "co1", "name": "capek", "kind": "fallback", "models": ["openai/gpt-4o", "myprov/m"] }],
            "modelAliases": { "fast": "openai/gpt-4o-mini" },
            "customModels": [{ "providerAlias": "openai", "id": "x", "type": "llm" }],
            "mitmAlias": { "claude": { "a": "b" } },
            "pricing": { "openai": { "gpt-4o": { "input": 1 } } }
        });
        let rep = import_backup(&conn, &payload).unwrap();
        assert_eq!(rep.providers, 3);
        assert_eq!(rep.providers_adapted, 1);
        assert_eq!(rep.combos, vec!["capek"]);
        assert_eq!(
            rep.models,
            vec!["myprov/m".to_string(), "openai/gpt-4o".to_string()]
        );

        let (prov, base): (String, String) = conn
            .query_row("SELECT provider, json_extract(data,'$.baseUrl') FROM providerConnections WHERE id='c2'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(prov, "myprov");
        assert_eq!(base, "http://x/v1");

        // Sensitif tetap di data, tanpa ikut jadi kolom.
        let data: String = conn.query_row("SELECT data FROM providerConnections WHERE id='c1'", [], |r| r.get(0)).unwrap();
        assert!(data.contains("sk-1"));
        let (restricted, allow): (i64, Option<String>) = conn.query_row("SELECT accessRestricted, accessAllow FROM apiKeys WHERE id='k1'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(restricted, 1);
        assert!(allow.unwrap().contains('a'));

        let st: String = conn.query_row("SELECT data FROM settings WHERE id=1", [], |r| r.get(0)).unwrap();
        assert!(st.contains("fallback"));
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM kv", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 4);

        // Payload rusak di tengah -> rollback, data lama tetap.
        let bad = json!({
            "settings": { "port": 1 },
            "combos": [{ "id": "co1", "name": "capek", "models": [] }, { "name": "tanpa-id" }]
        });
        assert!(import_backup(&conn, &bad).is_err());
        let cnt: i64 = conn.query_row("SELECT COUNT(*) FROM combos", [], |r| r.get(0)).unwrap();
        assert_eq!(cnt, 1);
        let st2: String = conn.query_row("SELECT data FROM settings WHERE id=1", [], |r| r.get(0)).unwrap();
        assert!(st2.contains("fallback"));
    }
}
