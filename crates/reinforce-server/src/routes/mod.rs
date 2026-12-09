use axum::Json;
use axum::Router;
use axum::routing::get;
use serde_json::json;
use tower_http::trace::TraceLayer;

use crate::config::AuthMode;
use crate::embed;
use crate::error::ApiError;
use crate::state::AppState;

pub mod auth;
mod content;
mod entities;
mod export;
mod library;
pub mod oauth;
mod proposals;
mod settings;
mod study;
mod sync;
mod uploads;

pub fn router() -> Router<AppState> {
    let api = Router::new()
        .route("/meta", get(meta))
        .merge(auth::router())
        .merge(content::router())
        .merge(entities::router())
        .merge(export::router())
        .merge(library::router())
        .merge(proposals::router())
        .merge(settings::router())
        .merge(study::router())
        .merge(sync::router())
        .merge(uploads::router())
        .merge(oauth::api_router())
        .fallback(api_not_found);

    Router::new()
        .nest("/api", api)
        .merge(oauth::public_router())
        .fallback(static_fallback)
        .layer(TraceLayer::new_for_http())
}

async fn meta(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Json<serde_json::Value> {
    let mode: AuthMode = state.auth_mode;
    let site_name = state
        .with_db(move |database| {
            Ok(reinforce_core::settings_store::site_name(
                database.connection(),
            ))
        })
        .await
        .unwrap_or(None);
    Json(json!({
        "version": reinforce_core::VERSION,
        "auth_mode": mode.as_str(),
        "site_name": site_name,
    }))
}

async fn api_not_found() -> ApiError {
    ApiError::not_found("endpoint")
}

async fn static_fallback(
    axum::extract::State(_state): axum::extract::State<AppState>,
    uri: axum::http::Uri,
) -> axum::response::Response {
    embed::serve_spa(uri.path())
}
