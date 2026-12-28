//! Persisted HTTP Action definitions attached to Agent revisions.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Location of one OpenAPI operation parameter.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentActionParameter {
    /// Parameter name.
    pub name: String,
    /// `path`, `query` or `header`.
    pub location: String,
    /// Optional description.
    #[serde(default)]
    pub description: Option<String>,
    /// Whether the parameter is required.
    #[serde(default)]
    pub required: bool,
    /// JSON Schema for the value.
    #[serde(default = "default_schema")]
    pub schema: Value,
}

fn default_schema() -> Value {
    json!({"type": "string"})
}

/// Authentication mode used by an Agent Action.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentActionAuthType {
    /// No authentication.
    #[default]
    None,
    /// `Authorization: Bearer <secret>`.
    Bearer,
    /// A custom API-key header or query parameter.
    ApiKey,
}

/// Sealed Action definition stored in `agents.actions`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StoredAgentAction {
    /// Stable operation name; exposed as `action:<name>`.
    pub name: String,
    /// Description shown to the model.
    #[serde(default)]
    pub description: String,
    /// HTTP method.
    pub method: String,
    /// Absolute URL template.
    pub url: String,
    /// Path/query/header parameters.
    #[serde(default)]
    pub parameters: Vec<AgentActionParameter>,
    /// Optional JSON Schema for the request body.
    #[serde(default)]
    pub request_body: Option<Value>,
    /// Whether the request body is required.
    #[serde(default)]
    pub request_body_required: bool,
    /// Authentication mode.
    #[serde(default)]
    pub auth_type: AgentActionAuthType,
    /// Header or query parameter name for API-key authentication.
    #[serde(default)]
    pub auth_name: Option<String>,
    /// `header` or `query` for API-key authentication.
    #[serde(default)]
    pub auth_location: Option<String>,
    /// Base64 ciphertext of the authentication secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ciphertext: Option<String>,
    /// Base64 nonce of the authentication secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_nonce: Option<String>,
}

impl StoredAgentAction {
    /// Parses the JSON array stored on an Agent row.
    pub fn parse_list(value: &Value) -> Vec<Self> {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }

    /// Serializes a list for the JSONB column.
    pub fn list_to_value(actions: &[Self]) -> Value {
        serde_json::to_value(actions).unwrap_or_else(|_| json!([]))
    }

    /// Whether an encrypted authentication secret is present.
    pub fn has_secret(&self) -> bool {
        self.secret_ciphertext.is_some() && self.secret_nonce.is_some()
    }

    /// Returns a copy without credentials, used when installing shared Agents.
    pub fn without_secret(mut self) -> Self {
        self.secret_ciphertext = None;
        self.secret_nonce = None;
        self
    }
}
