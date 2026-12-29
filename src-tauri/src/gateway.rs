//! Embedded 9router gateway (vendored router9 engine).
//! Berjalan in-process di dalam app Krativex, listen di 127.0.0.1 saja
//! (tidak keluar dari HP) — UI memanggilnya lewat command `gateway_chat`.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tokio::sync::watch;

static GATEWAY_PORT: AtomicU16 = AtomicU16::new(0);
static GATEWAY_UP: AtomicBool = AtomicBool::new(false);
static SHUTDOWN_TX: Mutex<Option<watch::Sender<bool>>> = Mutex::new(None);

pub fn gateway_base() -> String {
    let port = GATEWAY_PORT.load(Ordering::Relaxed);
    if port == 0 {
        String::new()
    } else {
        format!("http://127.0.0.1:{}", port)
    }
}

pub fn db_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let db_dir = dir.join("router9");
    std::fs::create_dir_all(&db_dir).map_err(|e| e.to_string())?;
    Ok(db_dir.join("db.sqlite"))
}

/// Matikan requireLogin + requireApiKey di settings router9.
/// Gateway cuma listen di 127.0.0.1 (di dalam HP), jadi dashboard lokal
/// tidak perlu login yang butuh env INITIAL_PASSWORD.
fn ensure_local_settings(conn: &rusqlite::Connection) -> Result<(), String> {
    let settings = conn
        .query_row("SELECT data FROM settings WHERE id = 1", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap_or_else(|_| "{}".to_string());
    let mut s: serde_json::Value =
        serde_json::from_str(&settings).unwrap_or_else(|_| serde_json::json!({}));
    let obj = s
        .as_object_mut()
        .ok_or("settings router9 bukan object JSON")?;
    obj.insert("requireApiKey".into(), serde_json::json!(false));
    obj.insert("requireLogin".into(), serde_json::json!(false));
    let json = serde_json::to_string(&s).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO settings (id, data) VALUES (1, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
        rusqlite::params![json],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Start the embedded gateway. Idempotent-ish: stop dulu kalau sudah jalan.
pub async fn start(app: &tauri::AppHandle) -> Result<u16, String> {
    stop().await;

    let path = db_path(app)?;
    let pool =
        router9::db::init_pool(&path).map_err(|e| format!("init db gagal: {}", e))?;
    if let Ok(conn) = pool.get() {
        router9::db::migrate(&conn).map_err(|e| format!("migrasi db gagal: {}", e))?;
        // Krativex: gateway hanya listen di 127.0.0.1 dalam HP (single-user),
        // jadi dashboard 9router harus bisa dibuka tanpa login/API key.
        ensure_local_settings(&conn)?;
    }

    let engine = Arc::new(router9::routing::RoutingEngine::new(pool));
    let router = router9::api::build_router(engine);

    // Cari port bebas mulai dari 20128 (port default 9router).
    let mut bound = None;
    for port in 20128..21128 {
        let addr: SocketAddr = format!("127.0.0.1:{}", port)
            .parse()
            .map_err(|e| format!("alamat port {} tidak valid: {}", port, e))?;
        if let Ok(listener) = tokio::net::TcpListener::bind(addr).await {
            bound = Some((port, listener));
            break;
        }
    }
    let (port, listener) = bound.ok_or("tidak ada port bebas 20128-21127")?;

    let (tx, rx) = watch::channel(false);
    *SHUTDOWN_TX.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);

    let serve_app = router.into_make_service_with_connect_info::<SocketAddr>();
    tauri::async_runtime::spawn(async move {
        let _ = axum::serve(listener, serve_app)
            .with_graceful_shutdown(async move {
                let mut rx = rx;
                let _ = rx.changed().await;
            })
            .await;
    });

    GATEWAY_PORT.store(port, Ordering::Relaxed);
    GATEWAY_UP.store(true, Ordering::Relaxed);
    Ok(port)
}

pub async fn stop() {
    // Ambil sender di dalam scope sempit — MutexGuard nggak boleh
    // menyeberang .await (future harus Send buat tauri command).
    let tx = {
        let mut guard = SHUTDOWN_TX.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    if let Some(tx) = tx {
        let _ = tx.send(true);
        // beri waktu task lama melepas port
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    GATEWAY_UP.store(false, Ordering::Relaxed);
}

pub async fn restart(app: &tauri::AppHandle) -> Result<u16, String> {
    start(app).await
}

#[derive(serde::Serialize)]
pub struct GatewayStatus {
    pub running: bool,
    pub port: u16,
}

#[tauri::command]
pub async fn gateway_status(app: tauri::AppHandle) -> Result<GatewayStatus, String> {
    let port = GATEWAY_PORT.load(Ordering::Relaxed);
    Ok(GatewayStatus {
        running: GATEWAY_UP.load(Ordering::Relaxed) && port != 0,
        port,
    })
}

#[tauri::command]
pub async fn gateway_restart(app: tauri::AppHandle) -> Result<u16, String> {
    restart(&app).await
}

/// Pesan error gateway yang bisa ditindaklanjuti user (bukan HTTP mentah).
/// Kasus nyata: DB belum punya akun upstream -> router9 balas 502
/// "No upstream accounts available" (combo cuma daftar model, bukan akun).
fn friendly_gateway_error(status: u16, body: &str, model: &str) -> String {
    let short: String = body.chars().take(300).collect();
    let lower = body.to_ascii_lowercase();
    if status == 502 && lower.contains("no upstream accounts available") {
        return format!(
            "Belum ada akun upstream yang bisa menjawab '{}' (gateway HTTP 502). \
             Buka 9Router -> Providers, hubungkan provider (API key / OAuth), \
             atau Import data.sqlite lewat menu, lalu coba lagi. \
             (detail router9: {})",
            model, short
        );
    }
    if status == 502 {
        return format!(
            "Gateway 502: provider upstream gagal/tidak tersedia untuk '{}'. \
             Cek koneksi & status provider di dashboard 9Router (Providers). Detail: {}",
            model, short
        );
    }
    format!("gateway HTTP {}: {}", status, short)
}

/// Chat lewat mesin router9 lokal: model = nama combo (mis. "capek")
/// atau "provider/model". Semua fallback, strikes, key dari DB lokal.
#[tauri::command]
pub async fn gateway_chat(
    model: String,
    messages: Vec<crate::ChatMessage>,
    system: Option<String>,
) -> Result<crate::ChatResult, String> {
    let base = gateway_base();
    if base.is_empty() {
        return Err("Gateway belum jalan".into());
    }

    let mut full = Vec::with_capacity(messages.len() + 1);
    if let Some(sys) = system {
        if !sys.trim().is_empty() {
            full.push(crate::ChatMessage {
                role: "system".into(),
                content: sys,
            });
        }
    }
    full.extend(messages);

    let body = serde_json::json!({
        "model": model,
        "messages": full,
        "stream": false
    });

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| e.to_string())?;

    let resp = client
        .post(format!("{}/v1/chat/completions", base))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("gateway tidak merespons: {}", e))?;

    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(friendly_gateway_error(status.as_u16(), &text, &model));
    }

    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("respons gateway rusak: {}", e))?;
    let content = json["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if content.is_empty() {
        let short: String = text.chars().take(300).collect();
        return Err(format!("gateway jawab kosong: {}", short));
    }

    Ok(crate::ChatResult {
        content,
        provider_used: "router9 (lokal)".into(),
        model_used: json["model"].as_str().unwrap_or(model.as_str()).to_string(),
        attempts: Vec::new(),
    })
}

/// Daftar nama combo yang tersedia di DB lokal (untuk dropdown UI).
#[tauri::command]
pub async fn gateway_combos(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    let path = db_path(&app)?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    // Buka koneksi singkat di blocking thread.
    let path2 = path.clone();
    let names = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<String>, String> {
        let conn = rusqlite::Connection::open(&path2).map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT name FROM combos ORDER BY name")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(names)
}

#[derive(serde::Serialize)]
pub struct ModelOption {
    /// ID yang dikirim ke router9, mis. "deepseek/deepseek-chat" atau "claude/claude-sonnet-5".
    pub id: String,
    /// Provider pemilik model (prefix sebelum '/').
    pub provider: String,
    /// Nama tampilan dari registry 9router (kosong untuk katalog dasar).
    pub name: String,
    /// true kalau provider punya koneksi aktif di DB lokal.
    pub connected: bool,
}

/// Daftar model untuk mode "Model" di picker Krativex:
/// 1) katalog chat dari `/api/models` (router9), tanpa combo & tanpa `/auto`;
/// 2) model dari registry 9router (`/dashboard/assets/provider-registry.json`)
///    untuk provider yang punya koneksi aktif di DB lokal (mis. setelah import data.sqlite).
#[tauri::command]
pub async fn gateway_models(app: tauri::AppHandle) -> Result<Vec<ModelOption>, String> {
    use std::collections::HashSet;

    let base = gateway_base();
    if base.is_empty() {
        return Err("Gateway belum jalan".into());
    }

    // Provider yang punya koneksi aktif (dibaca dari SQLite lokal).
    let path = db_path(&app)?;
    let active_list: Vec<String> = if path.exists() {
        let p2 = path.clone();
        tauri::async_runtime::spawn_blocking(move || -> Vec<String> {
            let mut out = Vec::new();
            if let Ok(conn) = rusqlite::Connection::open(&p2) {
                if let Ok(mut stmt) = conn
                    .prepare("SELECT DISTINCT provider FROM providerConnections WHERE isActive = 1")
                {
                    if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                        for r in rows.flatten() {
                            out.push(r);
                        }
                    }
                }
            }
            out
        })
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let active: HashSet<String> = active_list.iter().map(|s| s.to_lowercase()).collect();

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;

    let mut items: Vec<ModelOption> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1) Katalog dasar router9 (model chat non-combo).
    if let Ok(resp) = client.get(format!("{}/api/models", base)).send().await {
        if let Ok(v) = resp.json::<serde_json::Value>().await {
            if let Some(data) = v.get("data").and_then(|d| d.as_array()) {
                for m in data {
                    let id = m.get("id").and_then(|x| x.as_str()).unwrap_or("");
                    let kind = m.get("kind").and_then(|x| x.as_str()).unwrap_or("chat");
                    let owner = m.get("owned_by").and_then(|x| x.as_str()).unwrap_or("lain");
                    if id.is_empty()
                        || kind != "chat"
                        || owner == "combo"
                        || id.ends_with("/auto")
                    {
                        continue;
                    }
                    if seen.insert(id.to_string()) {
                        items.push(ModelOption {
                            id: id.to_string(),
                            provider: owner.to_string(),
                            name: String::new(),
                            connected: active.contains(&owner.to_lowercase()),
                        });
                    }
                }
            }
        }
    }

    // 2) Model dari provider-registry 9router untuk provider yang terhubung.
    if !active.is_empty() {
        if let Ok(resp) = client
            .get(format!("{}/dashboard/assets/provider-registry.json", base))
            .send()
            .await
        {
            if let Ok(reg) = resp.json::<Vec<serde_json::Value>>().await {
                for p in reg {
                    let pid = p.get("id").and_then(|x| x.as_str()).unwrap_or("");
                    if pid.is_empty() || !active.contains(&pid.to_lowercase()) {
                        continue;
                    }
                    if let Some(models) = p.get("models").and_then(|m| m.as_array()) {
                        for m in models {
                            let kind = m.get("kind").and_then(|x| x.as_str()).unwrap_or("chat");
                            if kind != "chat" {
                                continue;
                            }
                            let mid = m
                                .get("upstreamModelId")
                                .and_then(|x| x.as_str())
                                .or_else(|| m.get("id").and_then(|x| x.as_str()))
                                .unwrap_or("");
                            if mid.is_empty() {
                                continue;
                            }
                            let full = format!("{}/{}", pid, mid);
                            if seen.insert(full.clone()) {
                                let label = m
                                    .get("name")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or(mid)
                                    .to_string();
                                items.push(ModelOption {
                                    id: full,
                                    provider: pid.to_string(),
                                    name: label,
                                    connected: true,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // Provider terhubung dulu, lalu alfabetis.
    items.sort_by(|a, b| {
        (!a.connected, a.provider.to_lowercase(), a.id.to_lowercase()).cmp(&(
            !b.connected,
            b.provider.to_lowercase(),
            b.id.to_lowercase(),
        ))
    });
    Ok(items)
}

#[derive(serde::Serialize)]
pub struct ImportReport {
    pub providers_adapted: usize,
    pub providers_total: usize,
    pub combos: Vec<String>,
}

/// Import data.sqlite dari 9router laptop (dikirim sebagai base64 dari UI).
/// Menyalin ke app data, meng-adaptasi konvensi provider (prefix + baseUrl),
/// mematikan kebutuhan API key (gateway cuma di 127.0.0.1 dalam HP),
/// lalu restart gateway.
#[tauri::command]
pub async fn import_router_db(
    app: tauri::AppHandle,
    data_base64: String,
) -> Result<ImportReport, String> {
    use base64::Engine;

    let raw = base64::engine::general_purpose::STANDARD
        .decode(data_base64.trim())
        .map_err(|e| format!("base64 rusak: {}", e))?;

    // Validasi header SQLite
    if raw.len() < 16 || &raw[..15] != b"SQLite format 3" {
        return Err("File bukan database SQLite yang valid".into());
    }

    let target = db_path(&app)?;

    // Tulis + adaptasi di file sementara dulu (aman: gagal = asli tak tersentuh)
    let tmp = target.with_extension("sqlite.import");
    std::fs::write(&tmp, &raw).map_err(|e| e.to_string())?;

    let tmp2 = tmp.clone();
    let report = tauri::async_runtime::spawn_blocking(move || -> Result<ImportReport, String> {
        let conn = rusqlite::Connection::open(&tmp2).map_err(|e| e.to_string())?;

        // 1) Adaptasi provider openai-compatible-chat-<uuid> -> prefix + baseUrl
        let mut adapted = 0usize;
        let mut total = 0usize;
        {
            let mut stmt = conn
                .prepare("SELECT id, provider, data FROM providerConnections")
                .map_err(|e| e.to_string())?;
            let rows: Vec<(String, String, String)> = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            total = rows.len();

            for (id, provider, data) in rows {
                let mut v: serde_json::Value = match serde_json::from_str(&data) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if !provider.starts_with("openai-compatible-chat") {
                    continue;
                }
                let psd = v
                    .get("providerSpecificData")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let prefix = psd.get("prefix").and_then(|p| p.as_str()).unwrap_or("");
                let base_url = psd.get("baseUrl").and_then(|b| b.as_str()).unwrap_or("");
                if prefix.is_empty() || base_url.is_empty() {
                    continue;
                }
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("baseUrl".into(), serde_json::json!(base_url));
                    if let Some(p) = obj.get_mut("providerSpecificData").and_then(|x| x.as_object_mut()) {
                        p.remove("connectionProxyEnabled");
                        p.remove("connectionProxyUrl");
                        p.remove("connectionNoProxy");
                    }
                }
                let data_json = serde_json::to_string(&v).map_err(|e| e.to_string())?;
                conn.execute(
                    "UPDATE providerConnections SET provider = ?, data = ? WHERE id = ?",
                    rusqlite::params![prefix, data_json, id],
                )
                .map_err(|e| e.to_string())?;
                adapted += 1;
            }
        }

        // 2) Matikan kebutuhan API key + login (gateway cuma localhost di HP)
        ensure_local_settings(&conn)?;

        // 3) Daftar combo
        let mut combos = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT name FROM combos ORDER BY name")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for r in rows {
                combos.push(r.map_err(|e| e.to_string())?);
            }
        }

        drop(conn);

        Ok(ImportReport {
            providers_adapted: adapted,
            providers_total: total,
            combos,
        })
    })
    .await
    .map_err(|e| e.to_string())??;

    // 4) Atomik: ganti db.sqlite
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;

    // 5) Restart gateway agar DB baru terpakai
    restart(&app).await?;

    Ok(report)
}
