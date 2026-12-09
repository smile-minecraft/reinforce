use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct WebAssets;

const FALLBACK_HTML: &str = r#"<!doctype html>
<html lang="zh-Hant">
<head><meta charset="utf-8"><title>Reinforce</title></head>
<body><h1>Reinforce</h1><p>The WebApp bundle is not built. Run the frontend build to populate <code>web/dist</code>.</p></body>
</html>
"#;

const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";
const NO_CACHE: &str = "no-cache";
const NO_STORE: &str = "no-store";

fn cache_control_for(path: &str) -> &'static str {
    if path.starts_with("assets/") {
        IMMUTABLE_CACHE
    } else {
        NO_CACHE
    }
}

pub fn serve_spa(path: &str) -> Response {
    let requested = path.trim_start_matches('/');
    let candidate = if requested.is_empty() {
        "index.html"
    } else {
        requested
    };
    if candidate.starts_with("assets/") && WebAssets::get(candidate).is_none() {
        return (
            StatusCode::NOT_FOUND,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/plain; charset=utf-8"),
                ),
                (header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE)),
            ],
            "not found",
        )
            .into_response();
    }
    let (file, content_path) = match WebAssets::get(candidate) {
        Some(file) => (Some(file), candidate),
        None => (WebAssets::get("index.html"), "index.html"),
    };
    let Some(file) = file else {
        return (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/html; charset=utf-8"),
                ),
                (header::CACHE_CONTROL, HeaderValue::from_static(NO_CACHE)),
            ],
            FALLBACK_HTML,
        )
            .into_response();
    };
    let content_type = mime_for(content_path);
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(axum::body::Body::from(file.data.into_owned()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control_for(content_path)),
    );
    response
}

fn mime_for(path: &str) -> HeaderValue {
    let mime = if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".js") || path.ends_with(".mjs") {
        "text/javascript; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".json") || path.ends_with(".map") {
        "application/json; charset=utf-8"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".woff2") {
        "font/woff2"
    } else {
        "application/octet-stream"
    };
    HeaderValue::from_static(mime)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header_string(response: &Response, name: header::HeaderName) -> String {
        response
            .headers()
            .get(name)
            .expect("header is present")
            .to_str()
            .expect("header is valid UTF-8")
            .to_owned()
    }

    #[test]
    fn missing_hashed_asset_returns_404_text_plain() {
        let response = serve_spa("/assets/StudyHubPage-doesnotexist.js");

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let content_type = header_string(&response, header::CONTENT_TYPE);
        assert_ne!(content_type, "text/html; charset=utf-8");
        assert_eq!(content_type, "text/plain; charset=utf-8");
        assert_eq!(header_string(&response, header::CACHE_CONTROL), "no-store");
    }

    #[test]
    fn client_routes_still_fall_back_to_html() {
        for path in ["/study", "/notes/abc"] {
            let response = serve_spa(path);

            assert_eq!(response.status(), StatusCode::OK, "path: {path}");
            assert_eq!(
                header_string(&response, header::CONTENT_TYPE),
                "text/html; charset=utf-8",
                "path: {path}"
            );
            assert_eq!(
                header_string(&response, header::CACHE_CONTROL),
                "no-cache",
                "path: {path}"
            );
        }
    }

    #[test]
    fn asset_cache_control_is_immutable() {
        assert!(cache_control_for("assets/index-hash.js").contains("immutable"));
        assert_eq!(cache_control_for("index.html"), NO_CACHE);
        assert_eq!(cache_control_for("manifest.webmanifest"), NO_CACHE);
        assert_eq!(cache_control_for("favicon.svg"), NO_CACHE);

        // web/dist is gitignored and may not be built in this worktree.
        let Some(asset) = WebAssets::iter().find(|path| path.starts_with("assets/")) else {
            return;
        };
        let response = serve_spa(&format!("/{asset}"));

        assert_eq!(response.status(), StatusCode::OK);
        assert!(header_string(&response, header::CACHE_CONTROL).contains("immutable"));
    }
}
