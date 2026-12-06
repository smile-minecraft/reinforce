use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::routing::get;
use serde::Deserialize;
use serde_json::json;

use crate::auth::Principal;
use crate::error::{ApiError, ApiResult, JsonBody};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/settings", get(get_settings).put(put_settings))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsUpdate {
    review_required: bool,
}

async fn get_settings(
    State(state): State<AppState>,
    _principal: Principal,
) -> Json<serde_json::Value> {
    let review_required = state
        .with_db(move |database| {
            Ok(reinforce_core::settings_store::review_required(
                database.connection(),
            ))
        })
        .await
        .unwrap_or(true);
    Json(json!({ "review_required": review_required }))
}

async fn put_settings(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(request): JsonBody<SettingsUpdate>,
) -> ApiResult<Json<serde_json::Value>> {
    if !principal.policy.is_admin_session() {
        return Err(ApiError::forbidden("only the owner can change settings"));
    }
    state
        .with_db(move |database| {
            reinforce_core::settings_store::set_review_required(
                database.connection(),
                request.review_required,
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "review_required": request.review_required })))
}
