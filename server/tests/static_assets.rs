//! Static asset and build check contract: `/_uf/build.json`, `/uf-sw.js`, and the
//! pkg dir's `Cache-Control` for stamped and unstamped builds.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::header::CACHE_CONTROL;
use axum::http::{Request, StatusCode};
use axum::Router;
use leptos::config::LeptosOptions;
use server::static_asset_routes;
use tower::ServiceExt;

const STAMPED: &str = "pkg-20261218093000-0123456789ab";

/// A throwaway site root holding `<pkg_dir>/app.wasm`, removed on drop.
struct Site(PathBuf);

impl Site {
    fn new(name: &str, pkg_dir: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "server-static-assets-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join(pkg_dir)).expect("pkg dir");
        std::fs::write(root.join(pkg_dir).join("app.wasm"), b"\0asm").expect("wasm");
        Self(root)
    }

    fn routes(&self, pkg_dir: &str) -> Router {
        let options = LeptosOptions::builder()
            .output_name("app")
            .site_root(self.path().to_string_lossy().to_string())
            .site_pkg_dir(pkg_dir)
            .build();
        static_asset_routes(&options)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn get(app: &Router, path: &str) -> axum::response::Response {
    app.clone()
        .oneshot(Request::get(path).body(Body::empty()).expect("request"))
        .await
        .expect("response")
}

#[tokio::test]
async fn stamped_build_serves_build_json_and_immutable_pkg_files() {
    let site = Site::new("stamped", STAMPED);
    let app = site.routes(STAMPED);

    let res = get(&app, "/_uf/build.json").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[CACHE_CONTROL], "no-store");
    let body = axum::body::to_bytes(res.into_body(), 64 * 1024)
        .await
        .expect("body");
    let manifest: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(manifest["build"], STAMPED);
    assert_eq!(
        manifest["assets"],
        serde_json::json!([format!("/{STAMPED}/app.wasm")])
    );

    let res = get(&app, &format!("/{STAMPED}/app.wasm")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );

    let res = get(&app, "/uf-sw.js").await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn missing_pkg_file_is_never_cached() {
    let site = Site::new("missing", STAMPED);
    let app = site.routes(STAMPED);

    let res = get(&app, &format!("/{STAMPED}/missing.wasm")).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()[CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn unstamped_pkg_revalidates() {
    let site = Site::new("unstamped", "pkg");
    let app = site.routes("pkg");

    let res = get(&app, "/pkg/app.wasm").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[CACHE_CONTROL], "no-cache");

    let res = get(&app, "/_uf/build.json").await;
    assert_eq!(res.status(), StatusCode::OK);
}
