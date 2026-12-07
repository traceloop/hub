use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use utoipa::ToSchema;

pub use crate::types::ProviderType;

/// Represents different ways to store and retrieve secrets
#[derive(Serialize, Deserialize, Debug, ToSchema, Clone, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum SecretObject {
    #[serde(rename = "literal")]
    Literal {
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encrypted: Option<bool>, // Future: indicates if value is encrypted
    },

    #[serde(rename = "kubernetes")]
    Kubernetes {
        secret_name: String,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        namespace: Option<String>,
    },

    #[serde(rename = "environment")]
    Environment { variable_name: String },
}

impl SecretObject {
    /// Create a literal secret object from a string value
    pub fn literal(value: String) -> Self {
        Self::Literal {
            value,
            encrypted: None,
        }
    }

    /// Create a Kubernetes secret reference
    pub fn kubernetes(secret_name: String, key: String, namespace: Option<String>) -> Self {
        Self::Kubernetes {
            secret_name,
            key,
            namespace,
        }
    }

    /// Create an environment variable reference
    pub fn environment(variable_name: String) -> Self {
        Self::Environment { variable_name }
    }
}

/// Configuration specific to OpenAI providers.
#[derive(Serialize, Deserialize, Debug, ToSchema, Clone, PartialEq, Eq)]
pub struct OpenAIProviderConfig {
    pub api_key: SecretObject,
    pub organization_id: Option<String>,
    pub base_url: Option<String>,
}

/// Configuration specific to Anthropic providers.
#[derive(Serialize, Deserialize, Debug, ToSchema, Clone, PartialEq, Eq)]
pub struct AnthropicProviderConfig {
    pub api_key: SecretObject,
}

/// Configuration specific to Azure OpenAI providers.
#[derive(Serialize, Deserialize, Debug, ToSchema, Clone, PartialEq, Eq)]
pub struct AzureProviderConfig {
    pub api_key: SecretObject,
    pub resource_name: String,
    pub api_version: String,
    pub base_url: Option<String>,
}

/// Configuration specific to AWS Bedrock providers.
#[derive(Serialize, Deserialize, Debug, ToSchema, Clone, PartialEq, Eq)]
pub struct BedrockProviderConfig {
    pub aws_access_key_id: Option<SecretObject>,
    pub aws_secret_access_key: Option<SecretObject>,
    pub aws_session_token: Option<SecretObject>,
    pub region: String,
    pub use_iam_role: Option<bool>,
    pub inference_profile_id: Option<String>,
}

/// Configuration specific to Google VertexAI providers.
#[derive(Serialize, Deserialize, Debug, ToSchema, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VertexAIProviderConfig {
    pub project_id: Option<String>,
    pub location: Option<String>,
    pub credentials_path: Option<String>,
    pub api_key: Option<SecretObject>,
}

/// Enum to hold the configuration for different provider types.
/// The correct variant will be determined by the provider_type field in the request.
#[derive(Serialize, Deserialize, Debug, ToSchema, Clone, PartialEq)]
#[serde(untagged)]
pub enum ProviderConfig {
    VertexAI(VertexAIProviderConfig),   // 4 fields - most specific
    Azure(AzureProviderConfig),         // 3 fields
    Bedrock(BedrockProviderConfig),     // 4 fields but some optional
    OpenAI(OpenAIProviderConfig),       // 2 fields (1 optional) - must come before Anthropic
    Anthropic(AnthropicProviderConfig), // 1 field - least specific, must be last
}

// --- API Request DTOs ---

/// Request payload for creating a new provider configuration.
#[derive(Serialize, Debug, ToSchema)]
pub struct CreateProviderRequest {
    /// A unique, user-friendly name for this provider configuration.
    pub name: String,
    /// The type of the LLM provider.
    #[schema(value_type = String)] // Helps Utoipa represent the enum as a string
    pub provider_type: ProviderType,
    /// The specific configuration details for the provider type.
    pub config: ProviderConfig,
    /// Whether this provider configuration is enabled. Defaults to true if not provided.
    pub enabled: Option<bool>,
}

impl<'de> serde::Deserialize<'de> for CreateProviderRequest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        #[derive(serde::Deserialize)]
        struct CreateProviderRequestHelper {
            name: String,
            provider_type: ProviderType,
            config: serde_json::Value,
            enabled: Option<bool>,
        }

        let helper = CreateProviderRequestHelper::deserialize(deserializer)?;

        let config = ProviderConfig::from_json_strict(&helper.provider_type, helper.config)
            .map_err(|e| {
                D::Error::custom(format!(
                    "Failed to deserialize {} config: {e}",
                    helper.provider_type
                ))
            })?;

        Ok(CreateProviderRequest {
            name: helper.name,
            provider_type: helper.provider_type,
            config,
            enabled: helper.enabled,
        })
    }
}

/// Request payload for updating an existing provider configuration.
#[derive(Serialize, Deserialize, Debug, ToSchema)]
pub struct UpdateProviderRequest {
    /// A new unique, user-friendly name for this provider configuration.
    pub name: Option<String>,
    /// The new configuration, replacing the stored one. It is validated against the existing
    /// provider's type. A secret field holding the `"<Redacted>"` placeholder returned by
    /// reads keeps its stored value, unless the request also changes where that secret is
    /// sent (e.g. `base_url`), in which case the actual value must be sent. Fields that are
    /// left out are removed.
    #[schema(value_type = Option<ProviderConfig>)]
    pub config: Option<serde_json::Value>,
    /// Whether this provider configuration should be enabled.
    pub enabled: Option<bool>,
}

impl SecretObject {
    /// Returns a copy safe to return to API callers: a literal's value is replaced with
    /// [`REDACTED`](super::redaction::REDACTED); references are returned as-is.
    pub fn redacted(&self) -> Self {
        match self {
            Self::Literal { encrypted, .. } => Self::Literal {
                value: super::redaction::REDACTED.to_string(),
                encrypted: *encrypted,
            },
            other => other.clone(),
        }
    }
}

impl ProviderConfig {
    /// Deserializes a config using the provider's type, avoiding the ambiguity of the
    /// untagged enum (e.g. `{}` would otherwise parse as VertexAI).
    pub fn from_json(
        provider_type: &ProviderType,
        value: serde_json::Value,
    ) -> Result<Self, serde_json::Error> {
        Ok(match provider_type {
            ProviderType::OpenAI => Self::OpenAI(serde_json::from_value(value)?),
            ProviderType::Azure => Self::Azure(serde_json::from_value(value)?),
            ProviderType::Anthropic => Self::Anthropic(serde_json::from_value(value)?),
            ProviderType::Bedrock => Self::Bedrock(serde_json::from_value(value)?),
            ProviderType::VertexAI => Self::VertexAI(serde_json::from_value(value)?),
        })
    }

    /// Like [`from_json`](Self::from_json), but rejects fields the provider type does not
    /// have instead of dropping them. Use for configs sent by API callers.
    pub fn from_json_strict(
        provider_type: &ProviderType,
        value: serde_json::Value,
    ) -> Result<Self, String> {
        let config = Self::from_json(provider_type, value.clone()).map_err(|e| e.to_string())?;
        let canonical = serde_json::to_value(&config).map_err(|e| e.to_string())?;
        let unknown = super::redaction::unknown_fields(&value, &canonical);
        if !unknown.is_empty() {
            return Err(format!("unknown field(s): {}", unknown.join(", ")));
        }
        Ok(config)
    }

    /// Checks rules the field types alone don't enforce. Use for configs sent by API callers.
    ///
    /// Bedrock needs either both AWS keys or `use_iam_role: true`: the gateway has no other
    /// way to authenticate, and fails when it builds the client for a config with neither.
    ///
    /// VertexAI needs either `api_key` or both `project_id` and `location`, and a `location`
    /// the gateway accepts: it panics when it builds the provider otherwise.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Bedrock(c) => {
                let has_keys = c.aws_access_key_id.is_some() && c.aws_secret_access_key.is_some();
                if !has_keys && c.use_iam_role != Some(true) {
                    return Err(
                        "set both `aws_access_key_id` and `aws_secret_access_key`, or `use_iam_role: true`"
                            .to_string(),
                    );
                }
            }
            Self::VertexAI(c) => {
                fn non_empty(s: &Option<String>) -> Option<&str> {
                    s.as_deref().filter(|s| !s.is_empty())
                }
                let location = non_empty(&c.location);
                if c.api_key.is_none() && (non_empty(&c.project_id).is_none() || location.is_none())
                {
                    return Err("set `api_key`, or both `project_id` and `location`".to_string());
                }
                if let Some(location) = location {
                    crate::providers::vertexai::provider::VertexAIProvider::validate_location(
                        location,
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Returns a copy with every literal secret value replaced by the redacted placeholder.
    pub fn redacted(&self) -> Self {
        let redact_opt = |s: &Option<SecretObject>| s.as_ref().map(SecretObject::redacted);
        match self {
            Self::OpenAI(c) => Self::OpenAI(OpenAIProviderConfig {
                api_key: c.api_key.redacted(),
                ..c.clone()
            }),
            Self::Azure(c) => Self::Azure(AzureProviderConfig {
                api_key: c.api_key.redacted(),
                ..c.clone()
            }),
            Self::Anthropic(c) => Self::Anthropic(AnthropicProviderConfig {
                api_key: c.api_key.redacted(),
            }),
            Self::Bedrock(c) => Self::Bedrock(BedrockProviderConfig {
                aws_access_key_id: redact_opt(&c.aws_access_key_id),
                aws_secret_access_key: redact_opt(&c.aws_secret_access_key),
                aws_session_token: redact_opt(&c.aws_session_token),
                ..c.clone()
            }),
            Self::VertexAI(c) => Self::VertexAI(VertexAIProviderConfig {
                api_key: redact_opt(&c.api_key),
                ..c.clone()
            }),
        }
    }
}

// --- Internal Provider DTO ---

/// A provider configuration including its secrets. Internal use only (e.g. resolving
/// credentials for the live gateway config) — never serialize this to API callers;
/// convert it to [`ProviderResponse`] instead.
#[derive(Debug, PartialEq, Clone)]
pub struct ProviderDto {
    pub id: Uuid,
    pub name: String,
    pub provider_type: ProviderType,
    pub config: ProviderConfig,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// --- API Response DTO ---

/// Response payload representing a provider configuration.
/// Literal secret values (API keys, AWS credentials) in `config` are replaced with
/// `"<Redacted>"`; secret references (kubernetes, environment) are returned as-is.
#[derive(Debug, Serialize, ToSchema, PartialEq, Clone)]
pub struct ProviderResponse {
    pub id: Uuid,
    pub name: String,
    #[schema(value_type = String)]
    pub provider_type: ProviderType,
    /// Provider configuration. Literal secret values are returned as `"<Redacted>"`.
    pub config: ProviderConfig,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<ProviderDto> for ProviderResponse {
    fn from(dto: ProviderDto) -> Self {
        Self {
            id: dto.id,
            name: dto.name,
            provider_type: dto.provider_type,
            config: dto.config.redacted(),
            enabled: dto.enabled,
            created_at: dto.created_at,
            updated_at: dto.updated_at,
        }
    }
}

impl<'de> serde::Deserialize<'de> for ProviderResponse {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        #[derive(serde::Deserialize)]
        struct ProviderResponseHelper {
            id: Uuid,
            name: String,
            provider_type: ProviderType,
            config: serde_json::Value,
            enabled: bool,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
        }

        let helper = ProviderResponseHelper::deserialize(deserializer)?;
        let config =
            ProviderConfig::from_json(&helper.provider_type, helper.config).map_err(|e| {
                D::Error::custom(format!(
                    "Failed to deserialize {} config: {e}",
                    helper.provider_type
                ))
            })?;

        Ok(ProviderResponse {
            id: helper.id,
            name: helper.name,
            provider_type: helper.provider_type,
            config,
            enabled: helper.enabled,
            created_at: helper.created_at,
            updated_at: helper.updated_at,
        })
    }
}

// --- Model Definition DTOs ---

#[derive(Debug, Serialize, Deserialize, PartialEq, Clone, ToSchema)]
pub struct CreateModelDefinitionRequest {
    #[schema(example = "gpt-4o-openai")]
    pub key: String,
    #[schema(example = "gpt-4o")]
    pub model_type: String,
    pub provider_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!({"deployment": "my-deployment-id"}))]
    pub config_details: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Clone, ToSchema)]
pub struct UpdateModelDefinitionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "gpt-4o-openai-updated")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "gpt-4o-mini")]
    pub model_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")] // Option<Value> allows sending null to clear
    #[schema(example = json!({}))]
    pub config_details: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Clone, ToSchema)]
pub struct ModelDefinitionResponse {
    pub id: Uuid,
    pub key: String,
    pub model_type: String,
    // It's often useful to return the full provider details, or at least key info.
    // If ProviderResponse is too heavy, consider a slimmer ProviderInfo struct.
    pub provider: ProviderResponse,
    pub config_details: serde_json::Value,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// --- Pipeline & Model Routing DTOs ---

/// Represents a single model entry within a model router's configuration.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct ModelRouterModelEntryDto {
    /// The key of the ModelDefinition to use.
    #[schema(example = "gpt-4o-openai")]
    pub key: String,
    /// Priority of this model in the routing strategy (lower is higher priority).
    #[schema(example = 0)]
    pub priority: i32,
    // Future fields like 'weight', 'max_tokens_override', etc. can be added here.
    // pub weight: Option<f32>,
    // pub config_override: Option<serde_json::Value>,
}

/// Defines the strategy for how models are selected by the model router.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ModelRouterStrategyDto {
    #[default]
    Simple,
    /// Tries models in order of priority until one succeeds.
    OrderedFallback,
    /// Future: Randomly selects a model based on weights.
    WeightedRandom, // Add other strategies as needed
}

/// Configuration specific to the 'model-router' plugin.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct ModelRouterConfigDto {
    #[schema(value_type = String, example = "ordered_fallback")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<ModelRouterStrategyDto>,
    pub models: Vec<ModelRouterModelEntryDto>,
}

#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct LoggingConfigDto {
    #[schema(value_type = String, example = "debug")]
    pub level: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct TracingConfigDto {
    #[schema(value_type = String, example = "http://api.traceloop.com/v1/tracing")]
    pub endpoint: String,
    #[schema(value_type = SecretObject, example = "tl_1234567890abcdef")]
    pub api_key: SecretObject,
}

/// Supported plugin types for pipelines.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum PluginType {
    /// Model routing plugin for selecting models based on strategy.
    ModelRouter,
    /// Logging plugin for request/response logging.
    Logging,
    /// Tracing plugin for distributed tracing.
    Tracing,
}

impl std::fmt::Display for PluginType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginType::ModelRouter => write!(f, "model-router"),
            PluginType::Logging => write!(f, "logging"),
            PluginType::Tracing => write!(f, "tracing"),
        }
    }
}

impl std::str::FromStr for PluginType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "model-router" => Ok(PluginType::ModelRouter),
            "logging" => Ok(PluginType::Logging),
            "tracing" => Ok(PluginType::Tracing),
            _ => Err(format!("Unknown plugin type: {s}")),
        }
    }
}

/// Represents a generic plugin configuration for a pipeline.
/// The `config_data` field will be interpreted based on `plugin_type`.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct PipelinePluginConfigDto {
    /// Type of the plugin.
    #[schema(value_type = String, example = "model-router")]
    pub plugin_type: PluginType,
    /// JSON object containing the specific configuration for this plugin.
    /// For "model-router", this should deserialize to ModelRouterConfigDto.
    #[schema(example = json!({"strategy": "ordered_fallback", "models": [{"key": "gpt-4o", "priority": 0}]}))]
    pub config_data: serde_json::Value,
    /// Whether this plugin is enabled within the pipeline.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Order of execution for this plugin within the pipeline (lower is earlier).
    #[serde(default)]
    pub order_in_pipeline: i32,
}

fn default_true() -> bool {
    true
}

/// Request payload for creating a new pipeline.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct CreatePipelineRequestDto {
    /// A unique, user-friendly name for this pipeline.
    #[schema(example = "default_chat_pipeline")]
    pub name: String,
    /// Type of the pipeline (e.g., "chat", "completion").
    #[schema(example = "chat")]
    pub pipeline_type: String,
    /// Optional description for the pipeline.
    pub description: Option<String>,
    /// List of plugin configurations for this pipeline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<PipelinePluginConfigDto>,
    /// Whether this pipeline is enabled. Defaults to true.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Request payload for updating an existing pipeline.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct UpdatePipelineRequestDto {
    /// A new unique, user-friendly name for this pipeline.
    #[schema(example = "default_chat_pipeline_v2")]
    pub name: Option<String>,
    /// New type of the pipeline.
    #[schema(example = "chat_experimental")]
    pub pipeline_type: Option<String>,
    /// New optional description for the pipeline.
    pub description: Option<String>,
    /// New list of plugin configurations. If provided, this will replace all existing plugins.
    /// To modify a single plugin, fetch the pipeline, modify the plugins list, and send it back.
    pub plugins: Option<Vec<PipelinePluginConfigDto>>,
    /// Whether this pipeline should be enabled.
    pub enabled: Option<bool>,
}

/// A pipeline including the secrets in its plugin configs. Internal use only (e.g. resolving
/// credentials for the live gateway config) — never serialize this to API callers;
/// convert it to [`PipelineResponseDto`] instead.
#[derive(Debug, Clone, PartialEq)]
pub struct PipelineDto {
    pub id: Uuid,
    pub name: String,
    pub pipeline_type: String,
    pub description: Option<String>,
    pub plugins: Vec<PipelinePluginConfigDto>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Response payload representing a pipeline.
/// Literal secret values in plugin `config_data` (e.g. the tracing plugin's `api_key`) are
/// replaced with `"<Redacted>"`; secret references (kubernetes, environment) are returned as-is.
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema, PartialEq)]
pub struct PipelineResponseDto {
    pub id: Uuid,
    pub name: String,
    pub pipeline_type: String,
    pub description: Option<String>,
    pub plugins: Vec<PipelinePluginConfigDto>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The fields of a stored tracing config that [`TracingConfigDto`] has.
///
/// A row that doesn't parse (written outside the API) is not returned as stored: only
/// `endpoint` and `api_key` are kept, and an `api_key` that isn't a [`SecretObject`] (e.g. a
/// bare string) is replaced with the redacted placeholder, since redaction can't recognize it.
fn known_tracing_fields(config: &serde_json::Value) -> serde_json::Value {
    if let Ok(known) = serde_json::from_value::<TracingConfigDto>(config.clone())
        .and_then(|config| serde_json::to_value(&config))
    {
        return known;
    }
    let mut known = serde_json::Map::new();
    if let Some(endpoint) = config.get("endpoint") {
        known.insert("endpoint".to_string(), endpoint.clone());
    }
    if let Some(api_key) = config.get("api_key") {
        let api_key = serde_json::from_value::<SecretObject>(api_key.clone())
            .and_then(|secret| serde_json::to_value(&secret))
            .unwrap_or_else(|_| serde_json::Value::String(super::redaction::REDACTED.to_string()));
        known.insert("api_key".to_string(), api_key);
    }
    serde_json::Value::Object(known)
}

impl From<PipelineDto> for PipelineResponseDto {
    fn from(dto: PipelineDto) -> Self {
        let plugins = dto
            .plugins
            .into_iter()
            .map(|mut plugin| {
                // Tracing writes reject fields the type does not have, so don't return
                // ones a row stored before that check may hold: the client would send
                // them back and the update would fail.
                if plugin.plugin_type == PluginType::Tracing {
                    plugin.config_data = known_tracing_fields(&plugin.config_data);
                }
                super::redaction::redact_literal_secrets(&mut plugin.config_data);
                plugin
            })
            .collect();
        Self {
            id: dto.id,
            name: dto.name,
            pipeline_type: dto.pipeline_type,
            description: dto.description,
            plugins,
            enabled: dto.enabled,
            created_at: dto.created_at,
            updated_at: dto.updated_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vertexai_validate_rejects_configs_the_gateway_cannot_build() {
        let vertex = |project_id: Option<&str>, location: Option<&str>, api_key: bool| {
            ProviderConfig::VertexAI(VertexAIProviderConfig {
                project_id: project_id.map(str::to_string),
                location: location.map(str::to_string),
                credentials_path: None,
                api_key: api_key.then(|| SecretObject::literal("key".to_string())),
            })
        };

        assert!(
            vertex(Some("proj"), Some("us-central1"), false)
                .validate()
                .is_ok()
        );
        assert!(vertex(None, None, true).validate().is_ok());
        assert!(vertex(Some(""), Some(""), true).validate().is_ok());

        // Without an API key, the gateway needs both project and location.
        assert!(vertex(None, None, false).validate().is_err());
        assert!(vertex(Some("proj"), None, false).validate().is_err());
        assert!(vertex(Some("proj"), Some(""), false).validate().is_err());
        assert!(
            vertex(Some(""), Some("us-central1"), false)
                .validate()
                .is_err()
        );

        // A location the gateway would refuse, with or without an API key.
        assert!(
            vertex(Some("proj"), Some("us/central1"), false)
                .validate()
                .is_err()
        );
        assert!(vertex(None, Some("us central1"), true).validate().is_err());
    }

    #[test]
    fn test_provider_response_redacts_literal_secrets() {
        let dto = |config| ProviderDto {
            id: Uuid::nil(),
            name: "p".to_string(),
            provider_type: ProviderType::Bedrock,
            config,
            enabled: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let redacted = SecretObject::literal(crate::management::redaction::REDACTED.to_string());

        let openai = ProviderResponse::from(dto(ProviderConfig::OpenAI(OpenAIProviderConfig {
            api_key: SecretObject::literal("sk-secret".to_string()),
            organization_id: Some("org".to_string()),
            base_url: None,
        })));
        assert_eq!(
            openai.config,
            ProviderConfig::OpenAI(OpenAIProviderConfig {
                api_key: redacted.clone(),
                organization_id: Some("org".to_string()),
                base_url: None,
            })
        );
        assert!(
            !serde_json::to_string(&openai)
                .unwrap()
                .contains("sk-secret")
        );

        // Only literals are redacted; env / k8s references are kept.
        let env = SecretObject::environment("AWS_KEY".to_string());
        let k8s = SecretObject::kubernetes("aws".to_string(), "secret".to_string(), None);
        let bedrock = ProviderResponse::from(dto(ProviderConfig::Bedrock(BedrockProviderConfig {
            aws_access_key_id: Some(env.clone()),
            aws_secret_access_key: Some(k8s.clone()),
            aws_session_token: Some(SecretObject::literal("token".to_string())),
            region: "us-east-1".to_string(),
            use_iam_role: Some(false),
            inference_profile_id: None,
        })));
        assert_eq!(
            bedrock.config,
            ProviderConfig::Bedrock(BedrockProviderConfig {
                aws_access_key_id: Some(env),
                aws_secret_access_key: Some(k8s),
                aws_session_token: Some(redacted),
                region: "us-east-1".to_string(),
                use_iam_role: Some(false),
                inference_profile_id: None,
            })
        );
    }

    #[test]
    fn test_pipeline_response_redacts_literal_secrets() {
        let plugin = |config_data| PipelinePluginConfigDto {
            plugin_type: PluginType::Tracing,
            config_data,
            enabled: true,
            order_in_pipeline: 0,
        };
        let now = Utc::now();
        let pipeline = PipelineResponseDto::from(PipelineDto {
            id: Uuid::nil(),
            name: "p".to_string(),
            pipeline_type: "chat".to_string(),
            description: None,
            plugins: vec![
                plugin(serde_json::json!({
                    "endpoint": "http://trace",
                    "api_key": {"type": "literal", "value": "tl_secret"}
                })),
                plugin(serde_json::json!({
                    "endpoint": "http://trace",
                    "api_key": {"type": "environment", "variable_name": "TL_KEY"}
                })),
            ],
            enabled: true,
            created_at: now,
            updated_at: now,
        });

        assert_eq!(
            pipeline.plugins[0].config_data,
            serde_json::json!({
                "endpoint": "http://trace",
                "api_key": {"type": "literal", "value": crate::management::redaction::REDACTED}
            })
        );
        assert_eq!(
            pipeline.plugins[1].config_data,
            serde_json::json!({
                "endpoint": "http://trace",
                "api_key": {"type": "environment", "variable_name": "TL_KEY"}
            })
        );
    }

    #[test]
    fn test_pipeline_response_drops_unknown_tracing_fields() {
        let now = Utc::now();
        let plugin = |plugin_type, config_data| PipelinePluginConfigDto {
            plugin_type,
            config_data,
            enabled: true,
            order_in_pipeline: 0,
        };
        let pipeline = PipelineResponseDto::from(PipelineDto {
            id: Uuid::nil(),
            name: "p".to_string(),
            pipeline_type: "chat".to_string(),
            description: None,
            plugins: vec![
                plugin(
                    PluginType::Tracing,
                    serde_json::json!({
                        "endpoint": "http://trace",
                        "api_key": {"type": "literal", "value": "tl_secret"},
                        "headers": {"x-key": {"type": "literal", "value": "legacy"}}
                    }),
                ),
                // Lenient plugins keep the fields the gateway ignores.
                plugin(
                    PluginType::ModelRouter,
                    serde_json::json!({"models": [{"key": "a", "priority": 0, "weight": 1}]}),
                ),
            ],
            enabled: true,
            created_at: now,
            updated_at: now,
        });

        assert_eq!(
            pipeline.plugins[0].config_data,
            serde_json::json!({
                "endpoint": "http://trace",
                "api_key": {"type": "literal", "value": crate::management::redaction::REDACTED}
            })
        );
        assert_eq!(
            pipeline.plugins[1].config_data,
            serde_json::json!({"models": [{"key": "a", "priority": 0, "weight": 1}]})
        );
    }

    #[test]
    fn test_unparseable_tracing_row_returns_only_known_fields() {
        use crate::management::redaction::REDACTED;
        // Neither row parses as `TracingConfigDto`.
        let bare_string_key = serde_json::json!({
            "endpoint": "http://trace",
            "api_key": "tl_bare_secret",
            "headers": {"x-key": "legacy"}
        });
        let missing_endpoint = serde_json::json!({
            "api_key": {"type": "literal", "value": "tl_secret"},
            "headers": {"x-key": "legacy"}
        });
        let pipeline = PipelineResponseDto::from(PipelineDto {
            id: Uuid::nil(),
            name: "p".to_string(),
            pipeline_type: "chat".to_string(),
            description: None,
            plugins: [bare_string_key, missing_endpoint]
                .into_iter()
                .map(|config_data| PipelinePluginConfigDto {
                    plugin_type: PluginType::Tracing,
                    config_data,
                    enabled: true,
                    order_in_pipeline: 0,
                })
                .collect(),
            enabled: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        });

        assert_eq!(
            pipeline.plugins[0].config_data,
            serde_json::json!({"endpoint": "http://trace", "api_key": REDACTED})
        );
        assert_eq!(
            pipeline.plugins[1].config_data,
            serde_json::json!({"api_key": {"type": "literal", "value": REDACTED}})
        );
    }
    use serde_json::json;

    #[test]
    fn test_logging_config_dto_serialization() {
        let config = LoggingConfigDto {
            level: "debug".to_string(),
        };

        let serialized = serde_json::to_value(&config).unwrap();
        assert_eq!(serialized, json!({"level": "debug"}));
    }

    #[test]
    fn test_logging_config_dto_deserialization() {
        let json_data = json!({"level": "info"});
        let config: LoggingConfigDto = serde_json::from_value(json_data).unwrap();
        assert_eq!(config.level, "info");
    }

    #[test]
    fn test_tracing_config_dto_serialization() {
        let config = TracingConfigDto {
            endpoint: "http://api.traceloop.com/v1/tracing".to_string(),
            api_key: SecretObject::literal("test-api-key".to_string()),
        };

        let serialized = serde_json::to_value(&config).unwrap();
        assert_eq!(
            serialized,
            json!({
                "endpoint": "http://api.traceloop.com/v1/tracing",
                "api_key": {
                    "type": "literal",
                    "value": "test-api-key"
                }
            })
        );
    }

    #[test]
    fn test_tracing_config_dto_deserialization() {
        let json_data = json!({
            "endpoint": "http://localhost:8080/v1/tracing",
            "api_key": {
                "type": "environment",
                "variable_name": "TRACING_API_KEY"
            }
        });
        let config: TracingConfigDto = serde_json::from_value(json_data).unwrap();

        assert_eq!(config.endpoint, "http://localhost:8080/v1/tracing");
        assert_eq!(
            config.api_key,
            SecretObject::environment("TRACING_API_KEY".to_string())
        );
    }

    #[test]
    fn test_tracing_config_dto_with_kubernetes_secret() {
        let config = TracingConfigDto {
            endpoint: "https://trace.example.com/v1/traces".to_string(),
            api_key: SecretObject::kubernetes(
                "tracing-secrets".to_string(),
                "api-key".to_string(),
                Some("monitoring".to_string()),
            ),
        };

        let serialized = serde_json::to_value(&config).unwrap();
        let deserialized: TracingConfigDto = serde_json::from_value(serialized).unwrap();

        assert_eq!(deserialized.endpoint, config.endpoint);
        assert_eq!(deserialized.api_key, config.api_key);
    }

    #[test]
    fn test_pipeline_plugin_config_dto_with_logging() {
        let plugin_config = PipelinePluginConfigDto {
            plugin_type: PluginType::Logging,
            config_data: json!({"level": "error"}),
            enabled: true,
            order_in_pipeline: 1,
        };

        let serialized = serde_json::to_value(&plugin_config).unwrap();
        let deserialized: PipelinePluginConfigDto = serde_json::from_value(serialized).unwrap();

        assert_eq!(deserialized.plugin_type, PluginType::Logging);
        assert_eq!(deserialized.config_data, json!({"level": "error"}));
        assert!(deserialized.enabled);
        assert_eq!(deserialized.order_in_pipeline, 1);
    }

    #[test]
    fn test_pipeline_plugin_config_dto_with_tracing() {
        let plugin_config = PipelinePluginConfigDto {
            plugin_type: PluginType::Tracing,
            config_data: json!({
                "endpoint": "http://trace.example.com/v1/traces",
                "api_key": {
                    "type": "literal",
                    "value": "secret-key"
                }
            }),
            enabled: true,
            order_in_pipeline: 2,
        };

        let serialized = serde_json::to_value(&plugin_config).unwrap();
        let deserialized: PipelinePluginConfigDto = serde_json::from_value(serialized).unwrap();

        assert_eq!(deserialized.plugin_type, PluginType::Tracing);
        assert!(deserialized.enabled);
        assert_eq!(deserialized.order_in_pipeline, 2);

        // Verify the config_data can be deserialized to TracingConfigDto
        let tracing_config: TracingConfigDto =
            serde_json::from_value(deserialized.config_data).unwrap();
        assert_eq!(
            tracing_config.endpoint,
            "http://trace.example.com/v1/traces"
        );
        assert_eq!(
            tracing_config.api_key,
            SecretObject::literal("secret-key".to_string())
        );
    }

    #[test]
    fn test_create_pipeline_request_with_logging_and_tracing() {
        let request = CreatePipelineRequestDto {
            name: "test-pipeline".to_string(),
            pipeline_type: "chat".to_string(),
            description: Some("Test pipeline with logging and tracing".to_string()),
            plugins: vec![
                PipelinePluginConfigDto {
                    plugin_type: PluginType::Logging,
                    config_data: json!({"level": "debug"}),
                    enabled: true,
                    order_in_pipeline: 1,
                },
                PipelinePluginConfigDto {
                    plugin_type: PluginType::Tracing,
                    config_data: json!({
                        "endpoint": "http://trace.example.com/v1/traces",
                        "api_key": {
                            "type": "environment",
                            "variable_name": "TRACE_API_KEY"
                        }
                    }),
                    enabled: true,
                    order_in_pipeline: 2,
                },
            ],
            enabled: true,
        };

        let serialized = serde_json::to_value(&request).unwrap();
        let deserialized: CreatePipelineRequestDto = serde_json::from_value(serialized).unwrap();

        assert_eq!(deserialized.name, "test-pipeline");
        assert_eq!(deserialized.plugins.len(), 2);

        // Verify first plugin (logging)
        let logging_plugin = &deserialized.plugins[0];
        assert_eq!(logging_plugin.plugin_type, PluginType::Logging);
        let logging_config: LoggingConfigDto =
            serde_json::from_value(logging_plugin.config_data.clone()).unwrap();
        assert_eq!(logging_config.level, "debug");

        // Verify second plugin (tracing)
        let tracing_plugin = &deserialized.plugins[1];
        assert_eq!(tracing_plugin.plugin_type, PluginType::Tracing);
        let tracing_config: TracingConfigDto =
            serde_json::from_value(tracing_plugin.config_data.clone()).unwrap();
        assert_eq!(
            tracing_config.endpoint,
            "http://trace.example.com/v1/traces"
        );
        assert_eq!(
            tracing_config.api_key,
            SecretObject::environment("TRACE_API_KEY".to_string())
        );
    }
}
