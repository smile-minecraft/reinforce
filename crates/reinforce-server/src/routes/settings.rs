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

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsUpdate {
    #[serde(default)]
    review_required: Option<bool>,
    /// Absent leaves the site name unchanged; explicit null (or blank)
    /// clears the custom site name.
    #[serde(default, deserialize_with = "deserialize_site_name")]
    site_name: Option<Option<String>>,
}

fn deserialize_site_name<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

async fn get_settings(
    State(state): State<AppState>,
    _principal: Principal,
) -> Json<serde_json::Value> {
    let (review_required, site_name) = state
        .with_db(move |database| {
            Ok((
                reinforce_core::settings_store::review_required(database.connection()),
                reinforce_core::settings_store::site_name(database.connection()),
            ))
        })
        .await
        .unwrap_or((true, None));
    Json(json!({ "review_required": review_required, "site_name": site_name }))
}

async fn put_settings(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(request): JsonBody<SettingsUpdate>,
) -> ApiResult<Json<serde_json::Value>> {
    if !principal.policy.is_admin_session() {
        return Err(ApiError::forbidden("only the owner can change settings"));
    }
    let site_name_update = request.site_name;
    if let Some(Some(value)) = &site_name_update
        && value.trim().chars().count() > reinforce_core::settings_store::MAX_SITE_NAME_CHARS
    {
        return Err(ApiError::bad_request(
            "site_name",
            format!(
                "site name must be at most {} characters",
                reinforce_core::settings_store::MAX_SITE_NAME_CHARS
            ),
        ));
    }
    let review_required_update = request.review_required;
    let (review_required, site_name) = state
        .with_db(move |database| {
            if let Some(required) = review_required_update {
                reinforce_core::settings_store::set_review_required(
                    database.connection(),
                    required,
                )?;
            }
            if let Some(name) = &site_name_update {
                reinforce_core::settings_store::set_site_name(
                    database.connection(),
                    name.as_deref(),
                )?;
            }
            Ok((
                reinforce_core::settings_store::review_required(database.connection()),
                reinforce_core::settings_store::site_name(database.connection()),
            ))
        })
        .await?;
    Ok(Json(
        json!({ "review_required": review_required, "site_name": site_name }),
    ))
}
