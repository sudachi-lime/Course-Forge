//! The local web UI: study, look back at history, and manage card drafts.
//!
//! Pages are plain HTML forms built on the server, with no JavaScript. All the
//! rules come from `course-forge-core`, so the attempt-first gate applies here
//! exactly as it does on the command line.
//!
//! Running on localhost is not enough to be safe, because any website open in
//! your browser can send requests to it. Those are refused.

mod page;

use axum::Router;
use axum::extract::{Form, Path, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use tokio::net::TcpListener;

use course_forge_core::ai::{AiProvider, OllamaProvider};
use course_forge_core::config::AppPaths;
use course_forge_core::db::{Database, DbError};
use course_forge_core::policy::{GatedRequest, StudyRequest, enforce_study_gate};

/// What every request handler can see.
#[derive(Clone)]
struct App {
    paths: AppPaths,
    port: u16,
}

impl App {
    /// A fresh connection per request keeps things simple and lets the CLI use
    /// the same database at the same time.
    fn database(&self) -> Result<Database, Failure> {
        self.paths
            .ensure_dirs()
            .map_err(|e| Failure(e.to_string()))?;
        Ok(Database::open(self.paths.database_file())?)
    }
}

/// Something went wrong on our side. It is shown, never hidden behind an empty
/// page that looks like your data has gone.
struct Failure(String);

impl From<DbError> for Failure {
    fn from(error: DbError) -> Self {
        Self(error.to_string())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        eprintln!("error: {}", self.0);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html(page::failure(&self.0)),
        )
            .into_response()
    }
}

/// Build the routes. `port` must be the port the server listens on.
pub fn router(paths: AppPaths, port: u16) -> Router {
    let app = App { paths, port };
    Router::new()
        .route("/", get(home))
        .route("/health", get(|| async { "OK" }))
        .route("/study", post(study))
        .route("/cards", post(add_card))
        .route("/cards/:id/discard", post(discard_card))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

pub async fn serve(listener: TcpListener, paths: AppPaths) -> std::io::Result<()> {
    let port = listener.local_addr()?.port();
    axum::serve(listener, router(paths, port)).await
}

/// Did this request come from our own pages on this computer?
///
/// - The `Host` must be this computer. This stops DNS rebinding, where another
///   site points its own domain at 127.0.0.1 to read your data.
/// - A form post must have our own `Origin`, so other sites can't submit forms.
fn is_ours(request: &Request, port: u16) -> bool {
    let header_text = |name| {
        request
            .headers()
            .get(name)
            .and_then(|value: &HeaderValue| value.to_str().ok())
    };
    let host = header_text(header::HOST).unwrap_or_default();
    let host_ok = [format!("127.0.0.1:{port}"), format!("localhost:{port}")]
        .iter()
        .any(|allowed| allowed == host);
    let origin_ok = request.method() != Method::POST
        || header_text(header::ORIGIN) == Some(format!("http://{host}").as_str());
    host_ok && origin_ok
}

/// Runs around every request: refuse outsiders, then add safety headers.
async fn guard(State(app): State<App>, request: Request, next: Next) -> Response {
    if !is_ours(&request, app.port) {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    // No scripts, no outside resources, no framing.
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
             frame-ancestors 'none'",
        ),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Which "it worked" message to show after a redirect.
#[derive(Deserialize)]
struct Flash {
    done: Option<String>,
    /// The session just saved, so its feedback can be shown.
    session: Option<i64>,
}

async fn home(State(app): State<App>, Query(flash): Query<Flash>) -> Result<Html<String>, Failure> {
    // Only our own fixed messages are shown, never text from the address bar.
    let notice = match flash.done.as_deref() {
        Some("study") => Some("Attempt saved."),
        Some("no-model") => {
            Some("Attempt saved, but no feedback: Ollama did not answer. See the server's output.")
        }
        Some("card") => Some("Card added."),
        Some("discard") => Some("Card discarded."),
        _ => None,
    };
    let feedback = match flash.session {
        Some(id) => app.database()?.session(id)?.and_then(|s| s.feedback),
        None => None,
    };
    render(
        &app,
        page::Message::notice(notice).with_feedback(feedback),
        &Default::default(),
    )
}

fn render(app: &App, message: page::Message, typed: &page::Typed) -> Result<Html<String>, Failure> {
    let db = app.database()?;
    Ok(Html(page::home(
        &message,
        typed,
        &db.sessions()?,
        &db.pending_cards()?,
    )))
}

/// Show the page again with the reason, keeping what was typed so nobody loses
/// their attempt.
fn rejected(app: &App, reason: String, typed: page::Typed) -> Result<Response, Failure> {
    let html = render(app, page::Message::error(reason), &typed)?;
    Ok((StatusCode::UNPROCESSABLE_ENTITY, html).into_response())
}

async fn study(
    State(app): State<App>,
    Form(request): Form<StudyRequest>,
) -> Result<Response, Failure> {
    let typed = page::Typed::study(&request);
    let gated = match enforce_study_gate(request) {
        Ok(gated) => gated,
        Err(reason) => return rejected(&app, reason.to_string(), typed),
    };
    // Saved before asking the model, so a slow or missing model loses nothing.
    let id = app.database()?.record_session(&gated)?;
    let done = if ask_model(&app, id, &gated).await? {
        "study"
    } else {
        "no-model"
    };
    Ok(Redirect::to(&format!("/?done={done}&session={id}")).into_response())
}

/// Save the model's feedback on a session. Returns `false` if it should have
/// answered and didn't.
async fn ask_model(app: &App, id: i64, request: &GatedRequest) -> Result<bool, Failure> {
    let settings = app
        .paths
        .load_settings()
        .map_err(|e| Failure(e.to_string()))?
        .ollama;
    if !settings.enabled {
        return Ok(true);
    }
    // No database connection is held while waiting: it can take a while.
    let reply = match OllamaProvider::new(&settings) {
        Ok(provider) => provider.feedback(request).await,
        Err(e) => Err(e),
    };
    match reply {
        Ok(feedback) => {
            app.database()?.save_feedback(id, &feedback)?;
            Ok(true)
        }
        Err(e) => {
            eprintln!("no feedback: {e}");
            Ok(false)
        }
    }
}

#[derive(Deserialize)]
struct NewCard {
    course: String,
    front: String,
    back: String,
}

async fn add_card(State(app): State<App>, Form(card): Form<NewCard>) -> Result<Response, Failure> {
    let added = app
        .database()?
        .add_card_draft(&card.course, &card.front, &card.back);
    match added {
        Ok(_) => Ok(Redirect::to("/?done=card").into_response()),
        Err(error @ (DbError::Sqlite(_) | DbError::NewerSchema(_))) => Err(error.into()),
        // Anything else is a problem with what was typed.
        Err(reason) => {
            let typed = page::Typed {
                course: card.course,
                front: card.front,
                back: card.back,
                ..Default::default()
            };
            rejected(&app, reason.to_string(), typed)
        }
    }
}

async fn discard_card(State(app): State<App>, Path(id): Path<i64>) -> Result<Response, Failure> {
    match app.database()?.discard_card(id) {
        Ok(()) => Ok(Redirect::to("/?done=discard").into_response()),
        Err(reason @ DbError::NoPendingCard(_)) => {
            rejected(&app, reason.to_string(), Default::default())
        }
        Err(error) => Err(error.into()),
    }
}
