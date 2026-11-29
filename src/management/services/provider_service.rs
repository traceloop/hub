use serde_json;
use sqlx::{PgPool, types::Uuid};
use std::sync::Arc;

use crate::management::{
    db::{models::Provider as DbProvider, repositories::provider_repository::ProviderRepository},
    dto::{
        CreateProviderRequest, ProviderConfig, ProviderDto, ProviderType, UpdateProviderRequest,
    },
    errors::ApiError,
    redaction::SecretSpec,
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

        request.config.validate().map_err(|e| {
            ApiError::ValidationError(format!("Invalid {} config: {e}", request.provider_type))
        })?;

        let mut config_json_value = serde_json::to_value(&request.config)?;
        // A new provider has no stored secret, so a redacted placeholder can't be resolved.
        SecretSpec::for_provider(&request.provider_type)
            .restore(&mut config_json_value, None)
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

        let config = request
            .config
            .map(|incoming| Self::prepare_updated_config(&existing_provider, incoming))
            .transpose()?;

        // The stored secrets kept above come from `existing_provider`, so only write if the
        // row is still the one we read; otherwise a concurrent secret rotation would be undone.
        let updated_db_provider = self
            .repo
            .update(
                id,
                request.name.as_deref(),
                config,
                request.enabled,
                existing_provider.updated_at,
            )
            .await?;

        let Some(updated_db_provider) = updated_db_provider else {
            // No row matched: it was either deleted or changed since we read it.
            return Err(if self.repo.find_by_id(id).await?.is_none() {
                ApiError::NotFound(format!("Provider with ID {id} not found to update."))
            } else {
                ApiError::Conflict(format!(
                    "Provider with ID {id} was changed by another request; fetch it again and retry."
                ))
            });
        };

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

    /// Builds the config to store on update: resolves redacted placeholders against the
    /// stored secrets, then validates the result against the existing provider's type.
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

        SecretSpec::for_provider(&provider_type)
            .restore(&mut incoming, Some(&existing.config_details))
            .map_err(ApiError::ValidationError)?;

        // Strict: fields that don't belong to this provider type (e.g. a VertexAI-shaped
        // config sent to an Anthropic provider) are rejected instead of silently dropped.
        let config = ProviderConfig::from_json_strict(&provider_type, incoming)
            .and_then(|config| config.validate().map(|()| config))
            .map_err(|e| {
                ApiError::ValidationError(format!("Invalid {provider_type} config: {e}"))
            })?;
        Ok(serde_json::to_value(&config)?)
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
