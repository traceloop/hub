use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    response::Json,
    routing::{get, post},
};
use uuid::Uuid;

use crate::management::{
    AppState,
    dto::{CreateProviderRequest, ProviderResponse, UpdateProviderRequest},
    errors::ApiError,
};

/// Creates the Axum router for provider CRUD operations.
pub fn provider_routes() -> Router<AppState> {
    // No longer takes AppState, returns Router<AppState>
    Router::new()
        .route(
            "/",
            post(create_provider_handler).get(list_providers_handler),
        )
        .route(
            "/{id}",
            get(get_provider_handler)
                .put(update_provider_handler)
                .delete(delete_provider_handler),
        )
}

#[utoipa::path(
    post,
    path = "/api/v1/management/providers",
    request_body = CreateProviderRequest,
    responses(
        (status = 201, description = "Provider created successfully", body = ProviderResponse),
        (status = 400, description = "Invalid request", body = ApiError),
        (status = 409, description = "Conflict - provider name already exists", body = ApiError),
        (status = 500, description = "Internal server error", body = ApiError)
    ),
    tag = "Providers"
)]
#[axum::debug_handler]
async fn create_provider_handler(
    State(app_state): State<AppState>,
    Json(payload): Json<CreateProviderRequest>,
) -> Result<(StatusCode, Json<ProviderResponse>), ApiError> {
    let service = &app_state.provider_service;
    let provider = service.create_provider(payload).await?;
    Ok((StatusCode::CREATED, Json(provider.into())))
}

#[utoipa::path(
    get,
    path = "/api/v1/management/providers",
    responses(
        (status = 200, description = "List of providers", body = Vec<ProviderResponse>),
        (status = 500, description = "Internal server error", body = ApiError)
    ),
    tag = "Providers"
)]
#[axum::debug_handler]
async fn list_providers_handler(
    State(app_state): State<AppState>,
) -> Result<Json<Vec<ProviderResponse>>, ApiError> {
    let service = &app_state.provider_service;
    let providers = service.list_providers().await?;
    Ok(Json(providers.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    get,
    path = "/api/v1/management/providers/{id}",
    params(
        ("id" = Uuid, Path, description = "Provider ID")
    ),
    responses(
        (status = 200, description = "Provider found", body = ProviderResponse),
        (status = 404, description = "Provider not found", body = ApiError),
        (status = 500, description = "Internal server error", body = ApiError)
    ),
    tag = "Providers"
)]
#[axum::debug_handler]
async fn get_provider_handler(
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ProviderResponse>, ApiError> {
    let service = &app_state.provider_service;
    let provider = service.get_provider(id).await?;
    Ok(Json(provider.into()))
}

#[utoipa::path(
    put,
    path = "/api/v1/management/providers/{id}",
    request_body = UpdateProviderRequest,
    params(
        ("id" = Uuid, Path, description = "Provider ID")
    ),
    responses(
        (status = 200, description = "Provider updated successfully", body = ProviderResponse),
        (status = 400, description = "Invalid request", body = ApiError),
        (status = 404, description = "Provider not found", body = ApiError),
        (status = 409, description = "Conflict - provider name already exists, or the provider was changed by another request while this update was being applied (fetch it again and retry)", body = ApiError),
        (status = 500, description = "Internal server error", body = ApiError)
    ),
    tag = "Providers"
)]
#[axum::debug_handler]
async fn update_provider_handler(
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateProviderRequest>,
) -> Result<Json<ProviderResponse>, ApiError> {
    let service = &app_state.provider_service;
    let provider = service.update_provider(id, payload).await?;
    Ok(Json(provider.into()))
}

#[utoipa::path(
    delete,
    path = "/api/v1/management/providers/{id}",
    params(
        ("id" = Uuid, Path, description = "Provider ID")
    ),
    responses(
        (status = 204, description = "Provider deleted successfully"),
        (status = 404, description = "Provider not found", body = ApiError),
        (status = 500, description = "Internal server error", body = ApiError)
    ),
    tag = "Providers"
)]
#[axum::debug_handler]
async fn delete_provider_handler(
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let service = &app_state.provider_service;
    service.delete_provider(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
