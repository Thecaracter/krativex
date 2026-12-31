use serde::{Deserialize, Serialize};

mod gateway;
mod updater;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Provider {
    pub name: String,
    #[serde(alias = "baseUrl")]
    pub base_url: String,
    #[serde(alias = "apiKey", default)]
    pub api_key: String,
    #[serde(default)]
    pub models: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct ChatResult {
    pub content: String,
    pub provider_used: String,
    pub model_used: String,
    pub attempts: Vec<String>,
}

/// Mini-router: try every provider/model in order, fall back on failure.
#[tauri::command]
async fn chat(
    providers: Vec<Provider>,
    messages: Vec<ChatMessage>,
    system: Option<String>,
) -> Result<ChatResult, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;

    let mut attempts: Vec<String> = Vec::new();

    // System prompt (peran agent + aturan) selalu jadi pesan pertama.
    let mut full_messages: Vec<ChatMessage> = Vec::with_capacity(messages.len() + 1);
    if let Some(sys) = system {
        if !sys.trim().is_empty() {
            full_messages.push(ChatMessage {
                role: "system".into(),
                content: sys,
            });
        }
    }
    full_messages.extend(messages);

    for provider in &providers {
        for model in &provider.models {
            let url = format!(
                "{}/chat/completions",
                provider.base_url.trim_end_matches('/')
            );
            let body = serde_json::json!({
                "model": model,
                "messages": full_messages,
                "stream": false
            });

            let resp = client
                .post(&url)
                .bearer_auth(&provider.api_key)
                .json(&body)
                .send()
                .await;

            match resp {
                Ok(r) => {
                    let status = r.status();
                    if !status.is_success() {
                        let snippet = r.text().await.unwrap_or_default();
                        let short: String = snippet.chars().take(180).collect();
                        attempts.push(format!(
                            "{} / {} -> HTTP {}: {}",
                            provider.name, model, status, short
                        ));
                        continue;
                    }
                    let json: serde_json::Value = match r.json().await {
                        Ok(v) => v,
                        Err(e) => {
                            attempts.push(format!(
                                "{} / {} -> parse error: {}",
                                provider.name, model, e
                            ));
                            continue;
                        }
                    };
                    let content = json["choices"][0]["message"]["content"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    if content.is_empty() {
                        attempts.push(format!("{} / {} -> empty response", provider.name, model));
                        continue;
                    }
                    return Ok(ChatResult {
                        content,
                        provider_used: provider.name.clone(),
                        model_used: model.clone(),
                        attempts,
                    });
                }
                Err(e) => {
                    attempts.push(format!("{} / {} -> {}", provider.name, model, e));
                }
            }
        }
    }

    Err(format!(
        "Semua provider gagal:\n{}",
        attempts.join("\n")
    ))
}

#[tauri::command]
fn greet(name: &str) -> String {
    format!("Halo, {}! Selamat datang di Krativex.", name)
}

// Diagnostik UI -> logcat (tag RustStdoutStderr, prefix [krativex-ui]).
// Dipakai smoke test emulator untuk membuktikan posisi tombol & event klik nyata.
#[tauri::command]
fn ui_log(msg: String) {
    let one_line = msg.replace(['\n', '\r'], " ");
    eprintln!("[krativex-ui] {}", one_line);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_android_installer::init())
        .invoke_handler(tauri::generate_handler![
            chat,
            greet,
            ui_log,
            gateway::gateway_status,
            gateway::gateway_restart,
            gateway::gateway_chat,
            gateway::gateway_chat_cancel,
            gateway::gateway_combos,
            gateway::gateway_models,
            gateway::import_router_db,
            gateway::import_router_backup_json,
            updater::update_check,
            updater::update_download,
            updater::update_install,
            updater::update_cancel,
            updater::update_cleanup
        ])
        .setup(|app| {
            // Nyalakan mesin router9 di background saat app dibuka.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                match gateway::start(&handle).await {
                    Ok(port) => println!("Krativex gateway jalan di 127.0.0.1:{}", port),
                    Err(e) => eprintln!("gateway gagal start: {}", e),
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
