//! Keeps literal secret values out of management API responses, and restores the stored
//! secret when a client sends a redacted config back on update.
//!
//! A literal secret is a JSON object with `"type": "literal"` and a `value` (see
//! [`SecretObject::Literal`](super::dto::SecretObject)). On read its `value` is replaced with
//! [`REDACTED`]. Secret references (`kubernetes`, `environment`) carry no secret material
//! and are returned as-is.
//!
//! On write, each config type declares where its secrets live ([`SecretSpec`]). A literal
//! secret is only accepted in one of those fields, so reads never redact something a write
//! would not take back. There, a [`REDACTED`] placeholder means "keep the stored literal".
//! Everything else in the request replaces what is stored, so a field that is left out is
//! removed.

use serde_json::Value;

use super::dto::{PluginType, ProviderType};

/// Placeholder returned in place of a literal secret's value.
pub const REDACTED: &str = "<Redacted>";

fn is_literal(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("literal")
}

fn is_redacted_placeholder(value: &Value) -> bool {
    is_literal(value) && value.get("value").and_then(Value::as_str) == Some(REDACTED)
}

/// The shape reads redact: a literal that carries a `value`.
fn is_literal_with_value(value: &Value) -> bool {
    is_literal(value) && value.get("value").is_some()
}

/// Replaces the `value` of every literal secret in `value`, at any depth, with [`REDACTED`].
///
/// Reads redact by shape rather than by [`SecretSpec`] so that rows stored before configs
/// were validated strictly cannot leak a literal sitting in an undeclared field.
pub fn redact_literal_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let literal = map.get("type").and_then(Value::as_str) == Some("literal");
            for (key, child) in map.iter_mut() {
                if literal && key == "value" {
                    *child = Value::String(REDACTED.to_string());
                } else {
                    // Also the other keys of a literal: one may hold another literal.
                    redact_literal_secrets(child);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_literal_secrets),
        _ => {}
    }
}

/// Where a config type keeps its secrets, and which of its fields decide where those
/// secrets are sent. All of them are top-level fields of the config object.
#[derive(Debug)]
pub struct SecretSpec {
    /// Fields holding a [`SecretObject`](super::dto::SecretObject).
    pub secret_fields: &'static [&'static str],
    /// Fields that choose the host the secrets are sent to. A stored secret is only kept
    /// while these are unchanged; otherwise a caller who cannot read the secret could have
    /// it sent to a host of their choosing.
    pub destination_fields: &'static [&'static str],
}

const NO_SECRETS: SecretSpec = SecretSpec {
    secret_fields: &[],
    destination_fields: &[],
};

impl SecretSpec {
    pub fn for_provider(provider_type: &ProviderType) -> &'static SecretSpec {
        match provider_type {
            ProviderType::OpenAI => &SecretSpec {
                secret_fields: &["api_key"],
                destination_fields: &["base_url"],
            },
            ProviderType::Azure => &SecretSpec {
                secret_fields: &["api_key"],
                destination_fields: &["base_url", "resource_name"],
            },
            ProviderType::Anthropic => &SecretSpec {
                secret_fields: &["api_key"],
                destination_fields: &[],
            },
            // Bedrock and VertexAI only talk to AWS / Google hosts: the region goes through
            // the AWS SDK and the VertexAI location is validated before use.
            ProviderType::Bedrock => &SecretSpec {
                secret_fields: &[
                    "aws_access_key_id",
                    "aws_secret_access_key",
                    "aws_session_token",
                ],
                destination_fields: &[],
            },
            ProviderType::VertexAI => &SecretSpec {
                secret_fields: &["api_key"],
                destination_fields: &[],
            },
        }
    }

    pub fn for_plugin(plugin_type: &PluginType) -> &'static SecretSpec {
        match plugin_type {
            PluginType::Tracing => &SecretSpec {
                secret_fields: &["api_key"],
                destination_fields: &["endpoint"],
            },
            PluginType::ModelRouter | PluginType::Logging => &NO_SECRETS,
        }
    }

    /// Resolves [`REDACTED`] placeholders in `incoming` against the `stored` config (if any).
    ///
    /// A placeholder in a declared secret field is replaced with the stored literal. It is
    /// rejected when there is no stored literal to keep or when a destination field changes
    /// in the same request.
    ///
    /// A literal secret (placeholder or not) anywhere outside the declared secret fields is
    /// rejected too. Reads redact every literal by shape, so one stored in an undeclared
    /// field would come back as a placeholder that no later update could resolve.
    pub fn restore(&self, incoming: &mut Value, stored: Option<&Value>) -> Result<(), String> {
        // The scan below only looks at the config's fields, not at the config itself.
        if is_literal_with_value(incoming) {
            return Err(
                "`config` is a literal secret, which is only accepted in a secret field of this config"
                    .to_string(),
            );
        }
        if let Some(map) = incoming.as_object_mut() {
            for field in self.secret_fields {
                if !map.get(*field).is_some_and(is_redacted_placeholder) {
                    continue;
                }
                let stored_secret = stored
                    .and_then(|s| s.get(*field))
                    .filter(|s| is_literal(s))
                    .ok_or_else(|| {
                        format!(
                            "`config.{field}` holds the redacted placeholder but there is no stored secret to keep; send the actual value"
                        )
                    })?;
                for destination in self.destination_fields {
                    let new = map.get(*destination).unwrap_or(&Value::Null);
                    let old = stored
                        .and_then(|s| s.get(*destination))
                        .unwrap_or(&Value::Null);
                    if new != old {
                        return Err(format!(
                            "`config.{destination}` changes where `config.{field}` is sent, so the stored secret can't be kept; send the actual value"
                        ));
                    }
                }
                map.insert(field.to_string(), stored_secret.clone());
            }
        }

        let undeclared = match incoming {
            // The declared fields were handled above; a literal there is a real secret.
            Value::Object(map) => map
                .iter()
                .filter(|(key, _)| !self.secret_fields.contains(&key.as_str()))
                .find_map(|(key, child)| find_literal(child, &format!("config.{key}"))),
            other => find_literal(other, "config"),
        };
        match undeclared {
            Some(path) => Err(format!(
                "`{path}` holds a literal secret, which is only accepted in a secret field of this config; remove it"
            )),
            None => Ok(()),
        }
    }
}

fn find_literal(value: &Value, path: &str) -> Option<String> {
    if is_literal_with_value(value) {
        return Some(path.to_string());
    }
    match value {
        Value::Object(map) => map
            .iter()
            .find_map(|(key, child)| find_literal(child, &format!("{path}.{key}"))),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, child)| find_literal(child, &format!("{path}[{i}]"))),
        _ => None,
    }
}

/// Returns the paths of fields in `incoming` that its typed form does not have, where
/// `canonical` is that typed form serialized back to JSON. Explicit `null`s are ignored:
/// optional fields may be skipped when serializing.
///
/// Used on writes instead of `#[serde(deny_unknown_fields)]`, which would also apply when
/// reading rows that were stored before this check existed.
pub fn unknown_fields(incoming: &Value, canonical: &Value) -> Vec<String> {
    let mut unknown = Vec::new();
    collect_unknown_fields(incoming, canonical, "config", &mut unknown);
    unknown
}

fn collect_unknown_fields(incoming: &Value, canonical: &Value, path: &str, out: &mut Vec<String>) {
    match (incoming, canonical) {
        (Value::Object(incoming), Value::Object(canonical)) => {
            for (key, value) in incoming {
                if value.is_null() {
                    continue;
                }
                let child_path = format!("{path}.{key}");
                match canonical.get(key) {
                    Some(canonical_value) => {
                        collect_unknown_fields(value, canonical_value, &child_path, out)
                    }
                    None => out.push(child_path),
                }
            }
        }
        (Value::Array(incoming), Value::Array(canonical)) => {
            for (i, (value, canonical_value)) in incoming.iter().zip(canonical).enumerate() {
                collect_unknown_fields(value, canonical_value, &format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OPENAI: &SecretSpec = &SecretSpec {
        secret_fields: &["api_key"],
        destination_fields: &["base_url"],
    };

    fn placeholder() -> Value {
        json!({"type": "literal", "value": REDACTED})
    }

    #[test]
    fn redacts_literals_at_any_depth_and_keeps_references() {
        let mut value = json!({
            "api_key": {"type": "literal", "value": "sk-secret", "encrypted": false},
            "env_key": {"type": "environment", "variable_name": "KEY"},
            "headers": {"auth": {"type": "literal", "value": 12345}},
            "list": [{"type": "literal", "value": "in-array"}],
            "not_a_secret": {"type": "literal"},
            "endpoint": "http://x",
        });
        redact_literal_secrets(&mut value);
        assert_eq!(
            value,
            json!({
                "api_key": {"type": "literal", "value": REDACTED, "encrypted": false},
                "env_key": {"type": "environment", "variable_name": "KEY"},
                "headers": {"auth": {"type": "literal", "value": REDACTED}},
                "list": [{"type": "literal", "value": REDACTED}],
                "not_a_secret": {"type": "literal"},
                "endpoint": "http://x",
            })
        );
    }

    #[test]
    fn redacts_literals_nested_inside_a_literal() {
        let mut value = json!({
            "auth": {
                "type": "literal",
                "value": "outer",
                "fallback": {"type": "literal", "value": "sk-inner"},
                "others": [{"type": "literal", "value": "sk-in-array"}],
            },
        });
        redact_literal_secrets(&mut value);
        assert_eq!(
            value,
            json!({
                "auth": {
                    "type": "literal",
                    "value": REDACTED,
                    "fallback": {"type": "literal", "value": REDACTED},
                    "others": [{"type": "literal", "value": REDACTED}],
                },
            })
        );
    }

    #[test]
    fn placeholder_keeps_stored_literal() {
        let stored = json!({
            "api_key": {"type": "literal", "value": "sk-secret"},
            "organization_id": "old-org",
            "base_url": null,
        });
        let mut incoming = json!({"api_key": placeholder(), "organization_id": "new-org"});
        OPENAI.restore(&mut incoming, Some(&stored)).unwrap();
        assert_eq!(
            incoming,
            json!({
                "api_key": {"type": "literal", "value": "sk-secret"},
                "organization_id": "new-org",
            })
        );
    }

    #[test]
    fn omitted_and_replaced_secrets_are_not_restored() {
        let stored = json!({
            "aws_access_key_id": {"type": "literal", "value": "old-id"},
            "aws_session_token": {"type": "literal", "value": "old-token"},
            "region": "us-east-1",
        });
        let mut incoming = json!({
            "aws_access_key_id": {"type": "literal", "value": "new-id"},
            "region": "us-east-1",
        });
        let expected = incoming.clone();
        SecretSpec::for_provider(&ProviderType::Bedrock)
            .restore(&mut incoming, Some(&stored))
            .unwrap();
        assert_eq!(incoming, expected);
    }

    #[test]
    fn placeholder_is_rejected_when_destination_changes() {
        let stored = json!({
            "api_key": {"type": "literal", "value": "sk-secret"},
            "base_url": null,
        });
        let mut incoming =
            json!({"api_key": placeholder(), "base_url": "https://attacker.example"});
        let err = OPENAI.restore(&mut incoming, Some(&stored)).unwrap_err();
        assert!(err.contains("config.base_url"), "{err}");

        // The real secret may move to a new destination.
        let mut incoming = json!({
            "api_key": {"type": "literal", "value": "sk-secret"},
            "base_url": "https://proxy.example",
        });
        OPENAI.restore(&mut incoming, Some(&stored)).unwrap();
    }

    #[test]
    fn placeholder_without_stored_literal_is_rejected() {
        let mut incoming = json!({"api_key": placeholder()});
        let err = OPENAI.restore(&mut incoming, None).unwrap_err();
        assert!(err.contains("config.api_key"), "{err}");

        // A stored reference is never returned redacted, so there is no literal to keep.
        let stored = json!({"api_key": {"type": "environment", "variable_name": "KEY"}});
        assert!(OPENAI.restore(&mut incoming, Some(&stored)).is_err());
    }

    #[test]
    fn placeholder_outside_secret_fields_is_rejected() {
        let stored = json!({
            "api_key": {"type": "literal", "value": "sk-secret"},
            "exporters": [{"key": {"type": "literal", "value": "a"}}],
        });
        let mut incoming = json!({
            "api_key": placeholder(),
            "exporters": [{"key": placeholder()}],
        });
        let err = OPENAI.restore(&mut incoming, Some(&stored)).unwrap_err();
        assert!(err.contains("config.exporters[0].key"), "{err}");
    }

    #[test]
    fn literal_outside_secret_fields_is_rejected_even_without_placeholder() {
        // A plugin with no secret fields must not store something reads would redact.
        let mut incoming = json!({
            "models": [{"key": "a", "priority": 0}],
            "auth": {"type": "literal", "value": "sk-secret"},
        });
        let err = SecretSpec::for_plugin(&PluginType::ModelRouter)
            .restore(&mut incoming, None)
            .unwrap_err();
        assert!(err.contains("config.auth"), "{err}");

        // Not the redacted shape, so reads leave it alone and writes accept it.
        let mut incoming = json!({"models": [], "mode": {"type": "literal"}});
        SecretSpec::for_plugin(&PluginType::ModelRouter)
            .restore(&mut incoming, None)
            .unwrap();
    }

    #[test]
    fn config_that_is_itself_a_literal_is_rejected() {
        let mut incoming = json!({"type": "literal", "value": "s3cr3t", "level": "info"});
        let err = SecretSpec::for_plugin(&PluginType::Logging)
            .restore(&mut incoming, None)
            .unwrap_err();
        assert!(err.contains("`config`"), "{err}");
    }

    #[test]
    fn provider_specs_declare_every_secret_field() {
        use crate::management::dto::{
            AnthropicProviderConfig, AzureProviderConfig, BedrockProviderConfig,
            OpenAIProviderConfig, ProviderConfig, SecretObject, VertexAIProviderConfig,
        };
        let secret = || SecretObject::literal("s".to_string());
        let configs = [
            (
                ProviderType::OpenAI,
                ProviderConfig::OpenAI(OpenAIProviderConfig {
                    api_key: secret(),
                    organization_id: None,
                    base_url: None,
                }),
            ),
            (
                ProviderType::Azure,
                ProviderConfig::Azure(AzureProviderConfig {
                    api_key: secret(),
                    resource_name: "r".to_string(),
                    api_version: "v".to_string(),
                    base_url: None,
                }),
            ),
            (
                ProviderType::Anthropic,
                ProviderConfig::Anthropic(AnthropicProviderConfig { api_key: secret() }),
            ),
            (
                ProviderType::Bedrock,
                ProviderConfig::Bedrock(BedrockProviderConfig {
                    aws_access_key_id: Some(secret()),
                    aws_secret_access_key: Some(secret()),
                    aws_session_token: Some(secret()),
                    region: "us-east-1".to_string(),
                    use_iam_role: None,
                    inference_profile_id: None,
                }),
            ),
            (
                ProviderType::VertexAI,
                ProviderConfig::VertexAI(VertexAIProviderConfig {
                    project_id: None,
                    location: None,
                    credentials_path: None,
                    api_key: Some(secret()),
                }),
            ),
        ];
        for (provider_type, config) in configs {
            let json = serde_json::to_value(&config).unwrap();
            let mut secret_fields: Vec<&str> = json
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, v)| is_literal(v))
                .map(|(k, _)| k.as_str())
                .collect();
            secret_fields.sort_unstable();
            let mut declared = SecretSpec::for_provider(&provider_type)
                .secret_fields
                .to_vec();
            declared.sort_unstable();
            assert_eq!(secret_fields, declared, "{provider_type}");

            let redacted = config.redacted();
            assert_eq!(redacted.provider_type(), provider_type);
            let redacted = serde_json::to_value(&redacted).unwrap();
            for field in &declared {
                assert_eq!(
                    redacted[*field]["value"], REDACTED,
                    "{provider_type}.{field}"
                );
            }
        }
    }

    #[test]
    fn unknown_fields_are_found_at_any_depth() {
        let incoming = json!({
            "api_key": {"type": "environment", "variable_name": "K", "value": "sk-x"},
            "baseurl": "https://proxy",
            "organization_id": null,
            "encrypted": null,
            "models": [{"key": "a", "weight": 1}],
        });
        let canonical = json!({
            "api_key": {"type": "environment", "variable_name": "K"},
            "organization_id": null,
            "models": [{"key": "a"}],
        });
        let mut unknown = unknown_fields(&incoming, &canonical);
        unknown.sort_unstable();
        assert_eq!(
            unknown,
            vec![
                "config.api_key.value",
                "config.baseurl",
                "config.models[0].weight"
            ]
        );
    }
}
