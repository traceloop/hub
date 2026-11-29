//! Keeps literal secret values out of management API responses, and restores the stored
//! secret when a client sends a redacted config back on update.
//!
//! A literal secret is any JSON object with `"type": "literal"` (see
//! [`SecretObject::Literal`](super::dto::SecretObject)). On read its `value` is replaced with
//! [`REDACTED`]. Secret references (`kubernetes`, `environment`) carry no secret material
//! and are returned as-is.

use serde_json::Value;

/// Placeholder returned in place of a literal secret's value.
pub const REDACTED: &str = "<Redacted>";

/// `type` tags of [`SecretObject`](super::dto::SecretObject) variants.
const SECRET_TYPES: [&str; 3] = ["literal", "kubernetes", "environment"];

fn type_tag(value: &Value) -> Option<&str> {
    value.as_object()?.get("type")?.as_str()
}

fn is_secret_object(value: &Value) -> bool {
    type_tag(value).is_some_and(|t| SECRET_TYPES.contains(&t))
}

fn is_redacted_placeholder(value: &Value) -> bool {
    type_tag(value) == Some("literal")
        && value.get("value").and_then(Value::as_str) == Some(REDACTED)
}

/// Replaces the `value` of every literal secret in `value`, at any depth, with [`REDACTED`].
pub fn redact_literal_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("literal") {
                map.insert("value".to_string(), Value::String(REDACTED.to_string()));
                return;
            }
            map.values_mut().for_each(redact_literal_secrets);
        }
        Value::Array(items) => items.iter_mut().for_each(redact_literal_secrets),
        _ => {}
    }
}

/// Prepares an incoming config for storage, given the currently stored config (if any).
///
/// - A [`REDACTED`] placeholder is replaced with the stored secret at the same path.
/// - A secret field present in `stored` but left out of `incoming` is kept.
/// - An explicit `null` is respected (e.g. to clear an optional credential).
///
/// Fails if a placeholder has no stored secret to restore, so the placeholder itself is
/// never persisted as a credential.
pub fn restore_redacted_secrets(
    incoming: &mut Value,
    stored: Option<&Value>,
) -> Result<(), String> {
    restore_at(incoming, stored, "config")
}

fn restore_at(incoming: &mut Value, stored: Option<&Value>, path: &str) -> Result<(), String> {
    if is_redacted_placeholder(incoming) {
        return match stored {
            Some(s) if is_secret_object(s) => {
                *incoming = s.clone();
                Ok(())
            }
            _ => Err(format!(
                "`{path}` holds the redacted placeholder but there is no stored secret to keep; send the actual value"
            )),
        };
    }

    match incoming {
        Value::Object(map) => {
            let stored_map = stored.and_then(Value::as_object);
            if let Some(stored_map) = stored_map {
                for (key, stored_value) in stored_map {
                    if !map.contains_key(key) && is_secret_object(stored_value) {
                        map.insert(key.clone(), stored_value.clone());
                    }
                }
            }
            for (key, value) in map.iter_mut() {
                let child_stored = stored_map.and_then(|m| m.get(key));
                restore_at(value, child_stored, &format!("{path}.{key}"))?;
            }
        }
        Value::Array(items) => {
            let stored_items = stored.and_then(Value::as_array);
            for (i, value) in items.iter_mut().enumerate() {
                let child_stored = stored_items.and_then(|s| s.get(i));
                restore_at(value, child_stored, &format!("{path}[{i}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_literals_at_any_depth_and_keeps_references() {
        let mut value = json!({
            "api_key": {"type": "literal", "value": "sk-secret", "encrypted": false},
            "env_key": {"type": "environment", "variable_name": "KEY"},
            "headers": {"auth": {"type": "literal", "value": 12345}},
            "list": [{"type": "literal", "value": "in-array"}],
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
                "endpoint": "http://x",
            })
        );
        assert!(!value.to_string().contains("sk-secret"));
    }

    #[test]
    fn restores_placeholders_and_omitted_secrets() {
        let stored = json!({
            "api_key": {"type": "literal", "value": "sk-secret"},
            "other_key": {"type": "kubernetes", "secret_name": "s", "key": "k"},
            "headers": {"auth": {"type": "literal", "value": "nested-secret"}},
            "region": "us-east-1",
        });
        let mut incoming = json!({
            "api_key": {"type": "literal", "value": REDACTED},
            "headers": {"auth": {"type": "literal", "value": REDACTED}},
            "region": "eu-west-1",
        });
        restore_redacted_secrets(&mut incoming, Some(&stored)).unwrap();
        assert_eq!(
            incoming,
            json!({
                "api_key": {"type": "literal", "value": "sk-secret"},
                "other_key": {"type": "kubernetes", "secret_name": "s", "key": "k"},
                "headers": {"auth": {"type": "literal", "value": "nested-secret"}},
                "region": "eu-west-1",
            })
        );
    }

    #[test]
    fn new_values_and_explicit_null_win_over_stored() {
        let stored = json!({
            "api_key": {"type": "literal", "value": "old"},
            "session_token": {"type": "literal", "value": "old-token"},
            "region": "us-east-1",
        });
        let mut incoming = json!({
            "api_key": {"type": "literal", "value": "new"},
            "session_token": null,
        });
        restore_redacted_secrets(&mut incoming, Some(&stored)).unwrap();
        // Non-secret fields that are left out are not restored.
        assert_eq!(
            incoming,
            json!({"api_key": {"type": "literal", "value": "new"}, "session_token": null})
        );
    }

    #[test]
    fn placeholder_without_stored_secret_is_rejected() {
        let mut incoming = json!({"api_key": {"type": "literal", "value": REDACTED}});
        let err = restore_redacted_secrets(&mut incoming, None).unwrap_err();
        assert!(err.contains("config.api_key"), "{err}");

        let mut incoming = json!({"api_key": {"type": "literal", "value": REDACTED}});
        let stored = json!({"api_key": "not-a-secret-object"});
        assert!(restore_redacted_secrets(&mut incoming, Some(&stored)).is_err());
    }
}
