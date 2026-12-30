//! Drives the routes directly, without opening a network port.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use course_forge_core::config::AppPaths;
use course_forge_core::db::Database;
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:3000";

fn setup() -> (std::path::PathBuf, AppPaths, Router) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "cf-web-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = AppPaths::new(dir.join("config"), dir.join("data"));
    let app = course_forge_web::router(paths.clone(), 3000);
    (dir, paths, app)
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, String) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn get(host: &str) -> Request<Body> {
    Request::get("/")
        .header("host", host)
        .body(Body::empty())
        .unwrap()
}

fn post(uri: &str, origin: &str, form: &str) -> Request<Body> {
    Request::post(uri)
        .header("host", HOST)
        .header("origin", origin)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form.to_string()))
        .unwrap()
}

const OURS: &str = "http://127.0.0.1:3000";
const STUDY: &str = "mode=quiz&context=practice&prompt=TCP&attempt=";

#[tokio::test]
async fn gate_applies_and_typed_text_is_kept() {
    let (dir, paths, app) = setup();
    // A closed port, so tests never talk to a real model.
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(
        paths.config_file(),
        r#"{"ollama":{"url":"http://127.0.0.1:1"}}"#,
    )
    .unwrap();

    let (status, page) = send(&app, post("/study", OURS, &format!("{STUDY}no+idea"))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.contains("too short") && page.contains("no idea"));

    let good = format!("{STUDY}it+opens+connections+with+three+messages");
    let (status, _) = send(&app, post("/study", OURS, &good)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let db = Database::open(paths.database_file()).unwrap();
    assert_eq!(db.sessions().unwrap().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn other_sites_are_turned_away() {
    let (dir, _, app) = setup();

    let (status, _) = send(&app, get("evil.example:3000")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let form = "course=C1&front=q&back=a";
    let (status, _) = send(&app, post("/cards", "http://evil.example", form)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Neither request got as far as creating anything.
    assert!(!dir.exists());

    let (status, _) = send(&app, get("localhost:3000")).await;
    assert_eq!(status, StatusCode::OK);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn card_text_is_escaped() {
    let (dir, _, app) = setup();
    let form = "course=C1&front=%3Cscript%3Ex%3C%2Fscript%3E&back=a";
    send(&app, post("/cards", OURS, form)).await;

    let (_, page) = send(&app, get(HOST)).await;
    assert!(page.contains("&lt;script&gt;") && !page.contains("<script>"));
    std::fs::remove_dir_all(dir).unwrap();
}
