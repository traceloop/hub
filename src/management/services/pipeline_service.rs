use sqlx::types::Uuid;
use std::sync::Arc;

use crate::management::{
    db::models::PipelineWithPlugins, // Internal struct from repository
    // We'll need ModelDefinitionRepository for validating model keys in model-router
    db::repositories::model_definition_repository::ModelDefinitionRepository,
    db::repositories::pipeline_repository::PipelineRepository,
    dto::{
        CreatePipelineRequestDto, LoggingConfigDto, ModelRouterConfigDto, PipelineDto,
        PipelinePluginConfigDto, PluginType, TracingConfigDto, UpdatePipelineRequestDto,
    },
    errors::ApiError,
    redaction::restore_redacted_secrets,
};

#[derive(Debug)]
pub struct PipelineService {
    repo: Arc<PipelineRepository>,
    model_definition_repo: Arc<ModelDefinitionRepository>, // For validation
}

impl PipelineService {
    pub fn new(
        repo: Arc<PipelineRepository>,
        model_definition_repo: Arc<ModelDefinitionRepository>,
    ) -> Self {
        Self {
            repo,
            model_definition_repo,
        }
    }

    // Helper to map PipelineWithPlugins to PipelineDto
    fn map_db_pipeline_to_dto(
        &self,
        db_pipeline: PipelineWithPlugins,
    ) -> Result<PipelineDto, ApiError> {
        let mut plugin_dtos: Vec<PipelinePluginConfigDto> = Vec::new();
        for plugin_config in db_pipeline.plugins {
            // Here, we might want to validate/deserialize config_data if it's for model-router
            // For now, just pass it through as Value. Deserialization to specific types like
            // ModelRouterConfigDto can happen at the point of use or if strict typing is needed in response.
            let plugin_type = plugin_config
                .plugin_type
                .parse::<PluginType>()
                .map_err(|e| {
                    ApiError::InternalServerError(format!("Invalid plugin type in database: {e}"))
                })?;

            plugin_dtos.push(PipelinePluginConfigDto {
                plugin_type,
                config_data: plugin_config.config_data,
                enabled: plugin_config.enabled,
                order_in_pipeline: plugin_config.order_in_pipeline,
            });
        }

        Ok(PipelineDto {
            id: db_pipeline.id,
            name: db_pipeline.name,
            pipeline_type: db_pipeline.pipeline_type,
            description: db_pipeline.description,
            plugins: plugin_dtos,
            enabled: db_pipeline.enabled,
            created_at: db_pipeline.created_at,
            updated_at: db_pipeline.updated_at,
        })
    }

    // Renamed and focused for creation scenarios
    async fn validate_pipeline_for_creation(
        &self,
        name: &str,
        plugins: &[PipelinePluginConfigDto],
    ) -> Result<(), ApiError> {
        // Validate pipeline name uniqueness for new pipelines
        if self.repo.find_pipeline_by_name(name).await?.is_some() {
            return Err(ApiError::Conflict(format!(
                "Pipeline name '{name}' already exists"
            )));
        }
        // Validate plugin configurations
        self.validate_plugins_config(plugins).await
    }

    // New method specifically for validating plugin configurations
    async fn validate_plugins_config(
        &self,
        plugins: &[PipelinePluginConfigDto],
    ) -> Result<(), ApiError> {
        for plugin_dto in plugins {
            match plugin_dto.plugin_type {
                PluginType::ModelRouter => {
                    let model_router_config: ModelRouterConfigDto =
                        serde_json::from_value(plugin_dto.config_data.clone()).map_err(|e| {
                            ApiError::ValidationError(format!(
                                "Invalid model-router config_data: {e}"
                            ))
                        })?;
                    for model_entry in model_router_config.models {
                        if self
                            .model_definition_repo
                            .find_by_key(&model_entry.key)
                            .await?
                            .is_none()
                        {
                            return Err(ApiError::ValidationError(format!(
                                "ModelDefinition key '{}' not found for model-router",
                                model_entry.key
                            )));
                        }
                    }
                }
                PluginType::Logging => {
                    let _logging_config: LoggingConfigDto =
                        serde_json::from_value(plugin_dto.config_data.clone()).map_err(|e| {
                            ApiError::ValidationError(format!("Invalid logging config_data: {e}"))
                        })?;
                    // Additional validation for logging config can be added here
                }
                PluginType::Tracing => {
                    let _tracing_config: TracingConfigDto =
                        serde_json::from_value(plugin_dto.config_data.clone()).map_err(|e| {
                            ApiError::ValidationError(format!("Invalid tracing config_data: {e}"))
                        })?;
                    // Additional validation for tracing config can be added here
                }
            }
        }
        Ok(())
    }

    pub async fn create_pipeline(
        &self,
        mut request: CreatePipelineRequestDto,
    ) -> Result<PipelineDto, ApiError> {
        // A new pipeline has no stored secrets, so a redacted placeholder can't be resolved.
        for plugin in &mut request.plugins {
            restore_redacted_secrets(&mut plugin.config_data, None).map_err(|e| {
                ApiError::ValidationError(format!("{} plugin: {e}", plugin.plugin_type))
            })?;
        }
        // Use the more specific validation method for creation
        self.validate_pipeline_for_creation(&request.name, &request.plugins)
            .await?;
        let created_db_pipeline = self.repo.create_pipeline_with_plugins(&request).await?;
        self.map_db_pipeline_to_dto(created_db_pipeline)
    }

    pub async fn get_pipeline(&self, id: Uuid) -> Result<PipelineDto, ApiError> {
        let db_pipeline = self.repo.find_pipeline_by_id(id).await?;
        match db_pipeline {
            Some(p) => self.map_db_pipeline_to_dto(p),
            None => Err(ApiError::NotFound(format!(
                "Pipeline with ID {id} not found"
            ))),
        }
    }

    pub async fn get_pipeline_by_name(&self, name: &str) -> Result<PipelineDto, ApiError> {
        let db_pipeline = self.repo.find_pipeline_by_name(name).await?;
        match db_pipeline {
            Some(p) => self.map_db_pipeline_to_dto(p),
            None => Err(ApiError::NotFound(format!(
                "Pipeline with name '{name}' not found"
            ))),
        }
    }

    pub async fn list_pipelines(&self) -> Result<Vec<PipelineDto>, ApiError> {
        let db_pipelines = self.repo.list_pipelines().await?;
        db_pipelines
            .into_iter()
            .map(|p| self.map_db_pipeline_to_dto(p))
            .collect()
    }

    pub async fn update_pipeline(
        &self,
        id: Uuid,
        mut request: UpdatePipelineRequestDto,
    ) -> Result<PipelineDto, ApiError> {
        // Ensure pipeline exists before update
        let existing_pipeline = self.repo.find_pipeline_by_id(id).await?.ok_or_else(|| {
            ApiError::NotFound(format!("Pipeline with ID {id} not found for update"))
        })?;

        // Validate new name uniqueness if name is being changed
        if let Some(new_name) = &request.name {
            if let Some(found_pipeline_by_name) = self.repo.find_pipeline_by_name(new_name).await? {
                if found_pipeline_by_name.id != id {
                    // It's a different pipeline with the same new name
                    return Err(ApiError::Conflict(format!(
                        "Pipeline name '{new_name}' already exists"
                    )));
                }
            }
        }

        // Only validate plugins if they are provided in the request
        if let Some(plugins) = &mut request.plugins {
            // Keep stored secrets the request leaves out or sends back redacted (reads return
            // literal secrets as a placeholder). Plugins are unique per type within a pipeline.
            for plugin in plugins.iter_mut() {
                let plugin_type = plugin.plugin_type.to_string();
                let stored = existing_pipeline
                    .plugins
                    .iter()
                    .find(|p| p.plugin_type == plugin_type)
                    .map(|p| &p.config_data);
                restore_redacted_secrets(&mut plugin.config_data, stored)
                    .map_err(|e| ApiError::ValidationError(format!("{plugin_type} plugin: {e}")))?;
            }
            self.validate_plugins_config(plugins).await?;
        }
        let updated_db_pipeline = self.repo.update_pipeline(id, &request).await?;
        self.map_db_pipeline_to_dto(updated_db_pipeline)
    }

    pub async fn delete_pipeline(&self, id: Uuid) -> Result<(), ApiError> {
        let affected_rows = self.repo.delete_pipeline(id).await?;
        if affected_rows == 0 {
            return Err(ApiError::NotFound(format!(
                "Pipeline with ID {id} not found for deletion"
            )));
        }
        Ok(())
    }
}
