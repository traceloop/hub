use chrono::{DateTime, Utc};
use serde_json::Value as JsonValue;
use sqlx::{PgPool, Result, query, query_as, types::Uuid};

use crate::management::{db::models::Provider, dto::CreateProviderRequest};

// We might need CreateProviderRequest or similar DTOs if we pass parts of them directly,
// or we pass decomposed values (name, provider_type string, config_details JsonValue).

// For now, let's assume a simplified ProviderData struct or individual params for creation/update.

#[derive(Debug)] // Temporary struct for conveying data, replace with actual DTOs or decomposed params
pub struct CreateProviderData {
    pub name: String,
    pub provider_type: String, // as string, matching DB
    pub config_details: JsonValue,
    pub enabled: bool,
}

#[derive(Debug)] // Temporary struct
pub struct UpdateProviderData {
    pub name: Option<String>,
    pub config_details: Option<JsonValue>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone)] // Added Clone
pub struct ProviderRepository {
    pool: PgPool,
}

impl ProviderRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn create(
        &self,
        data: &CreateProviderRequest,
        provider_type_str: &str,
        config_json_value: JsonValue,
    ) -> Result<Provider> {
        let new_id = Uuid::new_v4(); // SQLx can often handle default UUIDs if schema is set up
        let enabled = data.enabled.unwrap_or(true);
        query_as!(
            Provider,
            r#"
            INSERT INTO hub_llmgateway_providers (id, name, provider_type, config_details, enabled)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, name, provider_type, config_details, enabled, created_at, updated_at
            "#,
            new_id,
            data.name,
            provider_type_str,
            config_json_value,
            enabled
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn find_by_id(&self, id: Uuid) -> Result<Option<Provider>> {
        query_as!(
            Provider,
            r#"
            SELECT id, name, provider_type, config_details, enabled, created_at, updated_at
            FROM hub_llmgateway_providers
            WHERE id = $1
            "#,
            id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn find_by_name(&self, name: &str) -> Result<Option<Provider>> {
        query_as!(
            Provider,
            r#"
            SELECT id, name, provider_type, config_details, enabled, created_at, updated_at
            FROM hub_llmgateway_providers
            WHERE name = $1
            "#,
            name
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list(&self) -> Result<Vec<Provider>> {
        query_as!(
            Provider,
            r#"
            SELECT id, name, provider_type, config_details, enabled, created_at, updated_at
            FROM hub_llmgateway_providers
            ORDER BY name
            "#
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Updates the provider if it is still at `expected_updated_at`, the version the caller
    /// read. `None` arguments keep the stored value. Returns `None` if the row was changed
    /// (or deleted) since it was read.
    pub async fn update(
        &self,
        id: Uuid,
        name: Option<&str>,
        config_details: Option<JsonValue>,
        enabled: Option<bool>,
        expected_updated_at: DateTime<Utc>,
    ) -> Result<Option<Provider>> {
        sqlx::query_as::<_, Provider>(
            r#"
            UPDATE hub_llmgateway_providers
            SET
                name = COALESCE($1, name),
                config_details = COALESCE($2, config_details),
                enabled = COALESCE($3, enabled),
                updated_at = now()
            WHERE id = $4 AND updated_at = $5
            RETURNING id, name, provider_type, config_details, enabled, created_at, updated_at
            "#,
        )
        .bind(name)
        .bind(config_details)
        .bind(enabled)
        .bind(id)
        .bind(expected_updated_at)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn delete(&self, id: Uuid) -> Result<u64> {
        let result = query!(
            r#"
            DELETE FROM hub_llmgateway_providers
            WHERE id = $1
            "#,
            id
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }
}
