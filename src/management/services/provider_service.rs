use serde_json;
use sqlx::{PgPool, types::Uuid};
use std::sync::Arc;

use crate::management::{
    db::{models::Provider as DbProvider, repositories::provider_repository::ProviderRepository},
    dto::{
        CreateProviderRequest, ProviderConfig, ProviderDto, ProviderType, UpdateProviderRequest,
    },
    errors::ApiError,
    redaction::restore_redacted_secrets,
};

#[derive(Clone)]
pub struct ProviderService {
    repo: Arc<ProviderRepository>,
}

impl ProviderService {
    pub fn new(pool: PgPool) -> Self {
        Self {
            repo: Arc::new(ProviderRepository::new(pool)),
        }
    }

    pub async fn create_provider(
        &self,
        request: CreateProviderRequest,
    ) -> Result<ProviderDto, ApiError> {
        if self.repo.find_by_name(&request.name).await?.is_some() {
            return Err(ApiError::Conflict(format!(
                "Provider with name '{}' already exists.",
                request.name
            )));
        }

        let provider_type_string_for_db = request.provider_type.to_string();

        let mut config_json_value = serde_json::to_value(&request.config)?;
        // A new provider has no stored secret, so a redacted placeholder can't be resolved.
        restore_redacted_secrets(&mut config_json_value, None)
            .map_err(ApiError::ValidationError)?;

        let db_provider = self
            .repo
            .create(&request, &provider_type_string_for_db, config_json_value)
            .await?;
        Self::map_db_provider_to_dto(db_provider)
    }

    pub async fn get_provider(&self, id: Uuid) -> Result<ProviderDto, ApiError> {
        let db_provider = self
            .repo
            .find_by_id(id)
            .await?
            .ok_or_else(|| ApiError::NotFound(format!("Provider with ID {id} not found.")))?;
        Self::map_db_provider_to_dto(db_provider)
    }

    pub async fn list_providers(&self) -> Result<Vec<ProviderDto>, ApiError> {
        let db_providers = self.repo.list().await?;
        db_providers
            .into_iter()
            .map(Self::map_db_provider_to_dto)
            .collect()
    }

    pub async fn update_provider(
        &self,
        id: Uuid,
        request: UpdateProviderRequest,
    ) -> Result<ProviderDto, ApiError> {
        let existing_provider = self.repo.find_by_id(id).await?.ok_or_else(|| {
            ApiError::NotFound(format!("Provider with ID {id} not found to update."))
        })?;

        if let Some(new_name) = &request.name {
            if new_name != &existing_provider.name
                && self.repo.find_by_name(new_name).await?.is_some()
            {
                return Err(ApiError::Conflict(format!(
                    "Another provider with name '{new_name}' already exists."
                )));
            }
        }

        let config_json_value_opt = match request.config.clone() {
            Some(incoming) => Some(Self::prepare_updated_config(&existing_provider, incoming)?),
            None => None,
        };

        let updated_db_provider = self
            .repo
            .update(id, &request, config_json_value_opt)
            .await?
            .ok_or_else(|| {
                ApiError::NotFound(format!(
                    "Provider with ID {id} not found after update attempt."
                ))
            })?;

        Self::map_db_provider_to_dto(updated_db_provider)
    }

    pub async fn delete_provider(&self, id: Uuid) -> Result<(), ApiError> {
        let affected_rows = self.repo.delete(id).await?;
        if affected_rows == 0 {
            Err(ApiError::NotFound(format!(
                "Provider with ID {id} not found, nothing deleted."
            )))
        } else {
            Ok(())
        }
    }

    pub fn deserialize_provider_config(
        provider_type: &ProviderType,
        config_details: &serde_json::Value,
    ) -> Result<ProviderConfig, ApiError> {
        Ok(ProviderConfig::from_json(
            provider_type,
            config_details.clone(),
        )?)
    }

    /// Builds the config to store on update: keeps stored secrets the request leaves out or
    /// sends back redacted, then validates the result against the existing provider's type.
    fn prepare_updated_config(
        existing: &DbProvider,
        mut incoming: serde_json::Value,
    ) -> Result<serde_json::Value, ApiError> {
        let provider_type: ProviderType = existing.provider_type.parse().map_err(|e| {
            ApiError::InternalServerError(format!(
                "Failed to parse provider_type '{}' from DB: {e}",
                existing.provider_type
            ))
        })?;

        restore_redacted_secrets(&mut incoming, Some(&existing.config_details))
            .map_err(ApiError::ValidationError)?;

        let config = ProviderConfig::from_json(&provider_type, incoming.clone()).map_err(|e| {
            ApiError::ValidationError(format!("Invalid {provider_type} config: {e}"))
        })?;
        let stored = serde_json::to_value(&config)?;

        // Reject fields that don't belong to this provider type (e.g. a VertexAI-shaped config
        // sent to an Anthropic provider) instead of silently dropping them.
        if let (Some(incoming_map), Some(stored_map)) = (incoming.as_object(), stored.as_object()) {
            let unknown: Vec<&str> = incoming_map
                .keys()
                .filter(|k| !stored_map.contains_key(*k))
                .map(String::as_str)
                .collect();
            if !unknown.is_empty() {
                return Err(ApiError::ValidationError(format!(
                    "Unknown field(s) for {provider_type} config: {}",
                    unknown.join(", ")
                )));
            }
        }

        Ok(stored)
    }

    fn map_db_provider_to_dto(db_provider: DbProvider) -> Result<ProviderDto, ApiError> {
        let provider_type_enum: ProviderType = db_provider.provider_type.parse().map_err(|e| {
            ApiError::InternalServerError(format!(
                "Failed to parse provider_type '{}' from DB: {e}",
                db_provider.provider_type
            ))
        })?;

        let config_enum =
            Self::deserialize_provider_config(&provider_type_enum, &db_provider.config_details)?;

        Ok(ProviderDto {
            id: db_provider.id,
            name: db_provider.name,
            provider_type: provider_type_enum,
            config: config_enum,
            enabled: db_provider.enabled,
            created_at: db_provider.created_at,
            updated_at: db_provider.updated_at,
        })
    }
}
