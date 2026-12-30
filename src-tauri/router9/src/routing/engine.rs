use crate::db::repos::settings::SettingsRepo;
use crate::db::DbPool;
use crate::headroom::HeadroomPipeline;
use crate::routing::account::AccountManager;
use crate::routing::combo::resolve_model_chain;
use crate::routing::executors::{ClaudeExecutor, DefaultExecutor, GeminiExecutor};
use crate::routing::model::parse_model;
use crate::routing::token_saver::TokenSaverPipeline;
use crate::translator::{ChatRequest, ClaudeTranslator, GeminiTranslator, OpenAiTranslator};
use reqwest::Client;
use std::sync::Arc;

/// Default OpenAI-compatible base URL for a provider whose connection does not
/// store its own `baseUrl`. `KROUTER_<PROVIDER>_BASE_URL` overrides the
/// default (used by CI to point providers at the local mock upstream).
fn default_provider_base_url(provider: &str) -> String {
    let env_key = format!(
        "KROUTER_{}_BASE_URL",
        provider.to_uppercase().replace('-', "_")
    );
    if let Ok(value) = std::env::var(&env_key) {
        let value = value.trim().to_string();
        if !value.is_empty() {
            return value;
        }
    }
    built_in_provider_base_url(provider)
}

fn built_in_provider_base_url(provider: &str) -> String {
    match provider {
        "anthropic" => "https://api.anthropic.com".to_string(),
        "gemini" => "https://generativelanguage.googleapis.com/v1beta/".to_string(),
        "openrouter" => "https://openrouter.ai/api/v1".to_string(),
        // Upstream transport: opencode-go now serves OpenAI-compatible chat on
        // /inference/go/openai/v1; opencode-zen on /zen/v1 (both Bearer auth).
        "opencode-go" => "https://opencode.ai/inference/go/openai/v1".to_string(),
        "opencode-zen" => "https://opencode.ai/zen/v1".to_string(),
        "nous" => "https://inference-api.nousresearch.com/v1".to_string(),
        _ => "https://api.openai.com/v1".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::built_in_provider_base_url;

    #[test]
    fn openrouter_without_saved_base_url_uses_openrouter_endpoint() {
        assert_eq!(
            built_in_provider_base_url("openrouter"),
            "https://openrouter.ai/api/v1"
        );
    }
}

#[derive(Clone)]
pub struct RoutingEngine {
    pub pool: DbPool,
    pub http_client: Client,
    pub account_mgr: AccountManager,
    pub headroom: Arc<HeadroomPipeline>,
}
pub struct DispatchResult {
    pub response: reqwest::Response,
    pub provider: String,
    pub model: String,
    pub connection_id: Option<String>,
}


impl RoutingEngine {
    pub fn new(pool: DbPool) -> Self {
        Self {
            pool,
            http_client: Client::builder().build().unwrap_or_default(),
            account_mgr: AccountManager::new(),
            headroom: Arc::new(HeadroomPipeline::new()),
        }
    }

    pub async fn dispatch_chat(&self, mut req: ChatRequest) -> Result<DispatchResult, (axum::http::StatusCode, String)> {
        let conn = self.pool.get().map_err(|e| {
            (axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("DB connection error: {}", e))
        })?;

        let settings = SettingsRepo::get(&conn).unwrap_or_default();
        let candidate_models = resolve_model_chain(&conn, &req.model);

        // Apply TokenSaverPipeline (Headroom + Caveman + Ponytail)
        TokenSaverPipeline::process(
            &mut req.messages,
            &self.headroom,
            settings.headroom_enabled,
            settings.caveman_level.as_deref(),
            settings.ponytail_level.as_deref(),
        );

        let mut last_error = String::from("No upstream accounts available");

        // Combo model loop
        for model_id in candidate_models {
            let parsed = parse_model(&model_id);
            let accounts = self.account_mgr.get_available_connections(&conn, &parsed.provider);

            if accounts.is_empty() {
                // If no connection in DB, check if provider has env key (e.g. OPENAI_API_KEY)
                let env_key_var = format!("{}_API_KEY", parsed.provider.to_uppercase());
                if let Ok(env_key) = std::env::var(&env_key_var) {
                    let base_url = std::env::var(format!("{}_BASE_URL", parsed.provider.to_uppercase()))
                        .unwrap_or_else(|_| match parsed.provider.as_str() {
                            "anthropic" => "https://api.anthropic.com".to_string(),
                            "gemini" => "https://generativelanguage.googleapis.com/v1beta/".to_string(),
                            _ => "https://api.openai.com/v1".to_string(),
                        });

                    let mut sub_req = req.clone();
                    sub_req.model = parsed.model.clone();

                    let res = self.send_to_upstream(&parsed.provider, &base_url, &env_key, &sub_req).await;
                    match res {
                        Ok(resp) if resp.status().is_success() => return Ok(DispatchResult {
                            response: resp, provider: parsed.provider, model: parsed.model, connection_id: None,
                        }),
                        Ok(resp) => {
                            last_error = format!("Upstream HTTP error: {}", resp.status());
                        }
                        Err(e) => {
                            last_error = format!("Upstream network error: {}", e);
                        }
                    }
                }
                continue;
            }

            // Account fallback loop
            for account in accounts {
                // Validasi allowlist model: jika connection punya daftar model, model yang diminta harus terdaftar.
                if let Some(models_array) = account.data.get("models").and_then(|m| m.as_array()) {
                    if !models_array.is_empty() {
                        let model_registered = models_array.iter().any(|m| {
                            if let Some(m_str) = m.as_str() {
                                m_str == parsed.model
                            } else if let Some(m_obj) = m.as_object() {
                                m_obj.get("id").and_then(|id| id.as_str()) == Some(parsed.model.as_str())
                            } else {
                                false
                            }
                        });
                        if !model_registered {
                            last_error = String::from("No upstream accounts available");
                            continue;
                        }
                    }
                }

                // Para provider Nous atau koneksi OAuth: selalu pakai access_token() agar refresh berjalan.
                // Untuk provider lain: gunakan stored_api_key jika ada.
                let api_key = if account.provider == "nous" || account.auth_type == "oauth" {
                    match crate::api::handlers::oauth::access_token(&self.pool, &account).await {
                        Ok(token) => token,
                        Err(message) => {
                            self.account_mgr.record_strike(&account.id);
                            last_error = format!("Account {} OAuth error: {}", account.id, message);
                            continue;
                        }
                    }
                } else {
                    let stored_api_key = account.data.get("apiKey")
                        .and_then(|k| k.as_str())
                        .filter(|key| !key.is_empty())
                        .map(str::to_owned);
                    match stored_api_key {
                        Some(key) => key,
                        None => match crate::api::handlers::oauth::access_token(&self.pool, &account).await {
                            Ok(token) => token,
                            Err(message) => {
                                self.account_mgr.record_strike(&account.id);
                                last_error = format!("Account {} OAuth error: {}", account.id, message);
                                continue;
                            }
                        },
                    }
                };

                let base_url = account.data.get("baseUrl")
                    .and_then(|b| b.as_str())
                    .filter(|url| !url.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| default_provider_base_url(&parsed.provider));

                let mut sub_req = req.clone();
                sub_req.model = parsed.model.clone();

                let res = self.send_to_upstream(&parsed.provider, &base_url, &api_key, &sub_req).await;
                match res {
                    Ok(resp) => {
                        let status = resp.status();
                        if status.is_success() {
                            self.account_mgr.clear_strikes(&account.id);
                            return Ok(DispatchResult {
                                response: resp, provider: parsed.provider, model: parsed.model, connection_id: Some(account.id.clone()),
                            });
                        } else if status.as_u16() == 429 || status.is_server_error() {
                            // Rate limit or temporary error: strike and fallback to next account
                            self.account_mgr.record_strike(&account.id);
                            last_error = format!("Account {} failed with status {}", account.id, status);
                            continue;
                        } else {
                            // Client error (e.g. 400 Bad Request): return immediately
                            return Ok(DispatchResult {
                                response: resp, provider: parsed.provider, model: parsed.model, connection_id: Some(account.id.clone()),
                            });
                        }
                    }
                    Err(e) => {
                        self.account_mgr.record_strike(&account.id);
                        last_error = format!("Account {} network error: {}", account.id, e);
                        continue;
                    }
                }
            }
        }

        Err((axum::http::StatusCode::BAD_GATEWAY, last_error))
    }

    async fn send_to_upstream(
        &self,
        provider: &str,
        base_url: &str,
        api_key: &str,
        req: &ChatRequest,
    ) -> Result<reqwest::Response, reqwest::Error> {
        match provider {
            "anthropic" => {
                let payload = ClaudeTranslator::to_anthropic_payload(req);
                ClaudeExecutor::execute_messages(&self.http_client, base_url, api_key, &payload).await
            }
            "gemini" => {
                let payload = GeminiTranslator::to_gemini_payload(req);
                GeminiExecutor::execute_generate(&self.http_client, base_url, api_key, &req.model, &payload).await
            }
            _ => {
                let payload = OpenAiTranslator::to_openai_payload(req);
                DefaultExecutor::execute_chat(&self.http_client, base_url, api_key, &payload).await
            }
        }
    }
}
