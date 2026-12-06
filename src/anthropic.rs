//! Minimal Anthropic Messages API client (blocking, via `ureq`/rustls) with
//! just the surface this agent needs: system prompt + tools + tool-use loop.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// A content block, in either direction. `tool_result` is only ever sent by us;
/// `text` / `tool_use` come back from the model. Unknown future block types
/// deserialize to `Otro` so the loop never panics.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
        #[serde(skip_serializing_if = "Option::is_none", default)]
        is_error: Option<bool>,
    },
    #[serde(other)]
    Otro,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: Vec<Block>,
}

impl Message {
    pub fn user_text(text: impl Into<String>) -> Self {
        Message {
            role: "user".into(),
            content: vec![Block::Text { text: text.into() }],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MessageResponse {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub model: String,
    pub content: Vec<Block>,
    #[serde(default)]
    pub stop_reason: Option<String>,
    #[serde(default)]
    pub usage: Option<Usage>,
}

pub struct Client {
    api_key: String,
    base_url: String,
    openrouter: bool,
    agent: ureq::Agent,
}

fn openrouter_key() -> Option<String> {
    std::env::var("OPENROUTER_API_KEY")
        .ok()
        .filter(|key| !key.is_empty())
}

pub fn configured_model(anthropic_default: &str) -> String {
    if openrouter_key().is_some() {
        std::env::var("OPENROUTER_MODEL").unwrap_or_else(|_| "google/gemini-3.1-flash-lite".into())
    } else {
        std::env::var("ANTHROPIC_MODEL").unwrap_or_else(|_| anthropic_default.into())
    }
}

impl Client {
    /// Use OpenRouter with a nonempty key, or the direct Anthropic configuration.
    pub fn from_env() -> Result<Self> {
        let openrouter_key = openrouter_key();
        let openrouter = openrouter_key.is_some();
        let (api_key, base_url) = match openrouter_key {
            Some(key) => (key, "https://openrouter.ai/api".into()),
            None => (
                std::env::var("ANTHROPIC_API_KEY")
                    .map_err(|_| anyhow!("Falta OPENROUTER_API_KEY o ANTHROPIC_API_KEY."))?,
                std::env::var("ANTHROPIC_BASE_URL")
                    .unwrap_or_else(|_| "https://api.anthropic.com".into()),
            ),
        };
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(10))
            .timeout_read(std::time::Duration::from_secs(120))
            .build();
        Ok(Client {
            api_key,
            base_url,
            openrouter,
            agent,
        })
    }

    fn message_request(&self) -> ureq::Request {
        let request = self
            .agent
            .post(&format!("{}/v1/messages", self.base_url))
            .set("content-type", "application/json");
        if self.openrouter {
            request.set("authorization", &format!("Bearer {}", self.api_key))
        } else {
            request
                .set("x-api-key", &self.api_key)
                .set("anthropic-version", "2023-06-01")
        }
    }

    pub fn create_message(
        &self,
        model: &str,
        max_tokens: u32,
        system: &str,
        tools: &[Value],
        messages: &[Message],
    ) -> Result<MessageResponse> {
        let body = json!({
            "model": model,
            "max_tokens": max_tokens,
            "system": system,
            "tools": tools,
            "messages": messages,
        });

        let resp = self.message_request().send_json(body);
        let provider = if self.openrouter {
            "OpenRouter"
        } else {
            "Anthropic"
        };

        match resp {
            Ok(r) => r
                .into_json::<MessageResponse>()
                .with_context(|| format!("decodificando la respuesta de {provider}")),
            Err(ureq::Error::Status(code, _)) if self.openrouter => {
                Err(anyhow!("OpenRouter API respondió {code}"))
            }
            Err(ureq::Error::Status(code, r)) => {
                let detail = r.into_string().unwrap_or_default();
                Err(anyhow!("Anthropic API respondió {code}: {detail}"))
            }
            Err(e) => Err(anyhow!("error de transporte hacia {provider}: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrouter_request_uses_only_bearer_auth() {
        let client = Client {
            api_key: "test-key".into(),
            base_url: "https://openrouter.ai/api".into(),
            openrouter: true,
            agent: ureq::agent(),
        };
        let request = client.message_request();

        assert_eq!(request.url(), "https://openrouter.ai/api/v1/messages");
        assert_eq!(request.header("authorization"), Some("Bearer test-key"));
        assert_eq!(request.header("x-api-key"), None);
        assert_eq!(request.header("anthropic-version"), None);
    }
}
