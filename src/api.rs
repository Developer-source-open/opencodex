use crate::agent::{self, new_id};
use crate::git;
use crate::models::{
    now_ms, Item, LlmMessage, PermissionMode, Project, ProjectView, Settings, Thread, ThreadEvent,
    ThreadSummary, ThreadView, ToolStatus,
};
use crate::provider;
use crate::state::{AppState, TurnHandle};
use crate::tools;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLES_CSS: &str = include_str!("../web/styles.css");
const FAVICON_SVG: &str = include_str!("../web/favicon.svg");

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/styles.css", get(styles_css))
        .route("/favicon.svg", get(favicon))
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/settings", patch(update_settings))
        .route("/api/models", get(list_models))
        .route("/api/fs", get(fs_list))
        .route("/api/projects", get(list_projects).post(add_project))
        .route("/api/projects/{id}", delete_project_route())
        .route("/api/projects/{id}/diff", get(project_diff))
        .route("/api/projects/{id}/git/summary", get(project_git_summary))
        .route("/api/projects/{id}/git/stage", post(git_stage))
        .route("/api/projects/{id}/git/unstage", post(git_unstage))
        .route("/api/projects/{id}/git/revert", post(git_revert))
        .route("/api/projects/{id}/git/commit", post(git_commit))
        .route("/api/projects/{id}/git/init", post(git_init))
        .route("/api/projects/{id}/run", post(run_manual_command))
        .route("/api/projects/{id}/open", post(open_project))
        .route("/api/threads", get(list_threads).post(create_thread))
        .route(
            "/api/threads/{id}",
            get(get_thread).patch(patch_thread).delete(delete_thread),
        )
        .route("/api/threads/{id}/turns", post(start_followup))
        .route("/api/threads/{id}/stop", post(stop_thread))
        .route("/api/threads/{id}/approve", post(approve_thread))
        .route("/api/threads/{id}/events", get(thread_events))
        .fallback(not_found)
        .layer(axum::middleware::from_fn(guard_local))
        .with_state(state)
}

fn delete_project_route() -> axum::routing::MethodRouter<Arc<AppState>> {
    axum::routing::delete(delete_project)
}

pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }
    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }
    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

async fn guard_local(request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !is_loopback_host(host) {
        return ApiError::bad("OpenCodex only accepts local connections.").into_response();
    }
    if let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        if !is_loopback_origin(origin) {
            return ApiError::bad("Cross-origin requests are not allowed.").into_response();
        }
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host_name(host.trim()), "127.0.0.1" | "localhost" | "::1")
}

fn is_loopback_origin(origin: &str) -> bool {
    let origin = origin.trim();
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    is_loopback_host(host)
}

fn text_response(content_type: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

async fn index() -> Response {
    let mut response = text_response("text/html; charset=utf-8", INDEX_HTML);
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'",
        ),
    );
    response
}

async fn app_js() -> Response {
    text_response("application/javascript; charset=utf-8", APP_JS)
}

async fn styles_css() -> Response {
    text_response("text/css; charset=utf-8", STYLES_CSS)
}

async fn favicon() -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        FAVICON_SVG,
    )
        .into_response()
}

async fn not_found() -> ApiError {
    ApiError::not_found("Not found.")
}

fn settings_view(settings: &Settings) -> Value {
    json!({
        "provider_base_url": settings.provider_base_url,
        "model": settings.model,
        "permission_mode": settings.permission_mode,
        "theme": settings.theme,
        "has_api_key": !settings.provider_api_key.trim().is_empty(),
    })
}

async fn bootstrap(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let (settings, projects, threads) = {
        let store = state.store.read().unwrap();
        (
            store.settings.clone(),
            store.projects.clone(),
            store.threads.values().cloned().collect::<Vec<_>>(),
        )
    };
    let project_views: Vec<ProjectView> = projects
        .into_iter()
        .map(|project| ProjectView {
            git: git::summary(Path::new(&project.path)),
            project,
        })
        .collect();
    let mut thread_views: Vec<ThreadSummary> = threads
        .iter()
        .map(|thread| state.thread_summary(thread))
        .collect();
    thread_views.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(Json(json!({
        "settings": settings_view(&settings),
        "projects": project_views,
        "threads": thread_views,
        "data_dir": state.data_dir.display().to_string(),
        "home_dir": crate::store::home_dir().map(|path| path.display().to_string()).unwrap_or_default(),
        "version": env!("CARGO_PKG_VERSION"),
    })))
}

fn expand_tilde(input: &str) -> PathBuf {
    let trimmed = input.trim();
    if trimmed == "~" {
        if let Some(home) = crate::store::home_dir() {
            return home;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = crate::store::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn project_path(state: &AppState, project_id: &str) -> ApiResult<PathBuf> {
    let store = state.store.read().unwrap();
    let project = store
        .projects
        .iter()
        .find(|project| project.id == project_id)
        .ok_or_else(|| ApiError::not_found("Project not found."))?;
    Ok(PathBuf::from(&project.path))
}

async fn list_projects(State(state): State<Arc<AppState>>) -> ApiResult<Json<Vec<ProjectView>>> {
    let projects = {
        let store = state.store.read().unwrap();
        store.projects.clone()
    };
    let views = projects
        .into_iter()
        .map(|project| ProjectView {
            git: git::summary(Path::new(&project.path)),
            project,
        })
        .collect();
    Ok(Json(views))
}

#[derive(Deserialize)]
struct AddProjectPayload {
    path: String,
}

async fn add_project(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<AddProjectPayload>,
) -> ApiResult<Json<ProjectView>> {
    let raw = payload.path.trim();
    if raw.is_empty() {
        return Err(ApiError::bad("Enter a folder path."));
    }
    let expanded = expand_tilde(raw);
    let canonical = fs::canonicalize(&expanded)
        .map_err(|_| ApiError::bad("That folder does not exist."))?;
    let metadata = fs::metadata(&canonical).map_err(|_| ApiError::bad("That folder cannot be read."))?;
    if !metadata.is_dir() {
        return Err(ApiError::bad("Choose a folder, not a file."));
    }
    if canonical.parent().is_none() {
        return Err(ApiError::bad("Choose a project folder, not the filesystem root."));
    }
    let data_dir = fs::canonicalize(&state.data_dir).unwrap_or_else(|_| state.data_dir.clone());
    if canonical.starts_with(&data_dir) {
        return Err(ApiError::bad("Choose a folder outside the OpenCodex data folder."));
    }
    let path_string = canonical.display().to_string();
    let mut store = state.store.write().unwrap();
    if let Some(existing) = store.projects.iter_mut().find(|project| project.path == path_string) {
        existing.last_opened_at = now_ms();
        let project = existing.clone();
        store.save_projects();
        drop(store);
        return Ok(Json(ProjectView {
            git: git::summary(Path::new(&project.path)),
            project,
        }));
    }
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("project")
        .to_string();
    let now = now_ms();
    let project = Project {
        id: new_id("project"),
        name,
        path: path_string,
        created_at: now,
        last_opened_at: now,
    };
    store.projects.push(project.clone());
    store.save_projects();
    drop(store);
    Ok(Json(ProjectView {
        git: git::summary(Path::new(&project.path)),
        project,
    }))
}

async fn delete_project(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let removed_threads: Vec<String> = {
        let mut store = state.store.write().unwrap();
        let Some(position) = store.projects.iter().position(|project| project.id == id) else {
            return Err(ApiError::not_found("Project not found."));
        };
        store.projects.remove(position);
        let thread_ids: Vec<String> = store
            .threads
            .values()
            .filter(|thread| thread.project_id == id)
            .map(|thread| thread.id.clone())
            .collect();
        for thread_id in &thread_ids {
            store.threads.remove(thread_id);
            store.delete_thread_file(thread_id);
        }
        store.save_projects();
        thread_ids
    };
    for thread_id in removed_threads {
        cancel_turn(&state, &thread_id);
    }
    Ok(Json(json!({ "ok": true })))
}

async fn list_threads(State(state): State<Arc<AppState>>) -> Json<Vec<ThreadSummary>> {
    let mut summaries: Vec<ThreadSummary> = {
        let store = state.store.read().unwrap();
        store
            .threads
            .values()
            .map(|thread| state.thread_summary(thread))
            .collect()
    };
    summaries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Json(summaries)
}

fn require_thread(state: &AppState, id: &str) -> ApiResult<Thread> {
    let store = state.store.read().unwrap();
    store
        .threads
        .get(id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("Thread not found."))
}

fn reserve_turn(state: &AppState, thread_id: &str) -> ApiResult<CancellationToken> {
    let cancel = CancellationToken::new();
    let mut turns = state.runtime.turns.lock().unwrap();
    if turns.contains_key(thread_id) {
        return Err(ApiError::conflict(
            "This thread is already running. Wait for it to finish or stop it first.",
        ));
    }
    turns.insert(
        thread_id.to_string(),
        TurnHandle {
            cancel: cancel.clone(),
            approval: None,
        },
    );
    Ok(cancel)
}

fn launch_turn(state: &Arc<AppState>, thread_id: &str, cancel: CancellationToken) {
    state.emit_state(thread_id);
    let state_clone = state.clone();
    let id = thread_id.to_string();
    tokio::spawn(async move {
        agent::run_turn(state_clone, id, cancel).await;
    });
}

fn begin_turn(state: &Arc<AppState>, thread_id: &str) -> ApiResult<()> {
    let cancel = reserve_turn(state, thread_id)?;
    launch_turn(state, thread_id, cancel);
    Ok(())
}

fn cancel_turn(state: &AppState, thread_id: &str) {
    let respond = {
        let mut turns = state.runtime.turns.lock().unwrap();
        if let Some(handle) = turns.get_mut(thread_id) {
            handle.cancel.cancel();
            handle.approval.take().map(|pending| pending.respond)
        } else {
            None
        }
    };
    if let Some(respond) = respond {
        let _ = respond.send(false);
    }
}

#[derive(Deserialize)]
struct CreateThreadPayload {
    project_id: String,
    text: String,
    model: Option<String>,
    permission_mode: Option<PermissionMode>,
}

async fn create_thread(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<CreateThreadPayload>,
) -> ApiResult<Json<ThreadView>> {
    let text = payload.text.trim().to_string();
    if text.is_empty() {
        return Err(ApiError::bad("Write a message first."));
    }
    let (project_path_str, default_model, default_permission) = {
        let store = state.store.read().unwrap();
        let project = store
            .projects
            .iter()
            .find(|project| project.id == payload.project_id)
            .ok_or_else(|| ApiError::bad("Choose a project first."))?;
        (
            project.path.clone(),
            store.settings.model.clone(),
            store.settings.permission_mode.clone(),
        )
    };
    if !Path::new(&project_path_str).is_dir() {
        return Err(ApiError::bad("The project folder is no longer available."));
    }
    let model = payload
        .model
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .unwrap_or(default_model);
    let permission_mode = payload.permission_mode.unwrap_or(default_permission);
    let now = now_ms();
    let thread = Thread {
        id: new_id("thread"),
        project_id: payload.project_id.clone(),
        title: agent::derive_title(&text),
        model,
        permission_mode,
        created_at: now,
        updated_at: now,
        items: vec![Item::User {
            id: new_id("item"),
            text: text.clone(),
            created_at: now,
        }],
        llm_history: vec![LlmMessage::user(text)],
    };
    {
        let mut store = state.store.write().unwrap();
        if let Some(project) = store.projects.iter_mut().find(|project| project.id == payload.project_id) {
            project.last_opened_at = now;
        }
        store.threads.insert(thread.id.clone(), thread.clone());
        store.save_thread(&thread);
        store.save_projects();
    }
    begin_turn(&state, &thread.id)?;
    let view = state.thread_view(&thread);
    Ok(Json(view))
}

async fn get_thread(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<ThreadView>> {
    let thread = require_thread(&state, &id)?;
    Ok(Json(state.thread_view(&thread)))
}

#[derive(Deserialize)]
struct PatchThreadPayload {
    title: Option<String>,
    model: Option<String>,
    permission_mode: Option<PermissionMode>,
}

async fn patch_thread(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<PatchThreadPayload>,
) -> ApiResult<Json<ThreadView>> {
    // Validate every field before changing anything, so a failed request leaves
    // the thread untouched.
    let new_title = match payload.title {
        Some(title) => {
            let title = title.trim();
            if title.is_empty() {
                return Err(ApiError::bad("The title cannot be empty."));
            }
            Some(title.chars().take(80).collect::<String>())
        }
        None => None,
    };
    let new_model = match payload.model {
        Some(model) => {
            let model = model.trim();
            if model.is_empty() {
                return Err(ApiError::bad("The model cannot be empty."));
            }
            Some(model.to_string())
        }
        None => None,
    };
    let updated = {
        let mut store = state.store.write().unwrap();
        let Some(thread) = store.threads.get_mut(&id) else {
            return Err(ApiError::not_found("Thread not found."));
        };
        if let Some(title) = new_title {
            thread.title = title;
        }
        if let Some(model) = new_model {
            thread.model = model;
        }
        if let Some(permission_mode) = payload.permission_mode {
            thread.permission_mode = permission_mode;
        }
        thread.updated_at = now_ms();
        let thread = thread.clone();
        store.save_thread(&thread);
        thread
    };
    state.emit_state(&id);
    Ok(Json(state.thread_view(&updated)))
}

async fn delete_thread(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    cancel_turn(&state, &id);
    {
        let mut store = state.store.write().unwrap();
        if store.threads.remove(&id).is_none() {
            return Err(ApiError::not_found("Thread not found."));
        }
        store.delete_thread_file(&id);
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct FollowupPayload {
    text: String,
    model: Option<String>,
}

async fn start_followup(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<FollowupPayload>,
) -> ApiResult<Json<ThreadView>> {
    let text = payload.text.trim().to_string();
    if text.is_empty() {
        return Err(ApiError::bad("Write a message first."));
    }
    {
        let store = state.store.read().unwrap();
        if !store.threads.contains_key(&id) {
            return Err(ApiError::not_found("Thread not found."));
        }
    }
    // Reserve the turn before touching the thread. That closes the race where two
    // follow-ups could both pass the check and leave a duplicate user message.
    let cancel = reserve_turn(&state, &id)?;
    let updated = {
        let mut store = state.store.write().unwrap();
        let Some(thread) = store.threads.get_mut(&id) else {
            drop(store);
            state.runtime.turns.lock().unwrap().remove(&id);
            return Err(ApiError::not_found("Thread not found."));
        };
        if let Some(model) = payload.model {
            let model = model.trim();
            if !model.is_empty() {
                thread.model = model.to_string();
            }
        }
        let now = now_ms();
        thread.items.push(Item::User {
            id: new_id("item"),
            text: text.clone(),
            created_at: now,
        });
        thread.llm_history.push(LlmMessage::user(text));
        thread.updated_at = now;
        let thread = thread.clone();
        store.save_thread(&thread);
        thread
    };
    launch_turn(&state, &id, cancel);
    Ok(Json(state.thread_view(&updated)))
}

async fn stop_thread(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    {
        let store = state.store.read().unwrap();
        if !store.threads.contains_key(&id) {
            return Err(ApiError::not_found("Thread not found."));
        }
    }
    cancel_turn(&state, &id);
    state.emit_state(&id);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ApprovePayload {
    approval_id: String,
    allow: bool,
}

async fn approve_thread(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<ApprovePayload>,
) -> ApiResult<Json<Value>> {
    let respond = {
        let mut turns = state.runtime.turns.lock().unwrap();
        let Some(handle) = turns.get_mut(&id) else {
            return Err(ApiError::conflict("This thread is not waiting for approval."));
        };
        let Some(pending) = handle.approval.as_ref() else {
            return Err(ApiError::conflict("This thread is not waiting for approval."));
        };
        if pending.request.id != payload.approval_id {
            return Err(ApiError::conflict("That approval request is no longer active."));
        }
        handle.approval.take().map(|pending| pending.respond)
    };
    if let Some(respond) = respond {
        let _ = respond.send(payload.allow);
    }
    state.emit_state(&id);
    Ok(Json(json!({ "ok": true })))
}

async fn thread_events(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Response> {
    {
        let store = state.store.read().unwrap();
        if !store.threads.contains_key(&id) {
            return Err(ApiError::not_found("Thread not found."));
        }
    }
    let receiver = state.subscribe(&id);
    let stream = futures_util::stream::unfold((receiver, true), |(mut receiver, first)| async move {
        if first {
            let data = serde_json::to_string(&ThreadEvent::Sync).unwrap_or_default();
            return Some((Ok::<Event, Infallible>(Event::default().data(data)), (receiver, false)));
        }
        loop {
            match receiver.recv().await {
                Ok(event) => {
                    let data = serde_json::to_string(&event).unwrap_or_default();
                    return Some((Ok(Event::default().data(data)), (receiver, false)));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let data = serde_json::to_string(&ThreadEvent::Sync).unwrap_or_default();
                    return Some((Ok(Event::default().data(data)), (receiver, false)));
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response())
}

#[derive(Deserialize)]
struct UpdateSettingsPayload {
    provider_base_url: Option<String>,
    provider_api_key: Option<String>,
    model: Option<String>,
    permission_mode: Option<PermissionMode>,
    theme: Option<String>,
}

async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<UpdateSettingsPayload>,
) -> ApiResult<Json<Value>> {
    // Work on a copy and only replace the live settings once every field is valid.
    let mut next = state.store.read().unwrap().settings.clone();
    if let Some(base_url) = payload.provider_base_url {
        let base_url = base_url.trim().trim_end_matches('/').to_string();
        let parsed = reqwest::Url::parse(&base_url)
            .map_err(|_| ApiError::bad("Enter a valid provider base URL."))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ApiError::bad("The provider base URL must start with http:// or https://."));
        }
        next.provider_base_url = base_url;
    }
    if let Some(api_key) = payload.provider_api_key {
        next.provider_api_key = api_key.trim().to_string();
    }
    if let Some(model) = payload.model {
        let model = model.trim();
        if model.is_empty() {
            return Err(ApiError::bad("The model name cannot be empty."));
        }
        next.model = model.to_string();
    }
    if let Some(permission_mode) = payload.permission_mode {
        next.permission_mode = permission_mode;
    }
    if let Some(theme) = payload.theme {
        let theme = theme.trim().to_lowercase();
        if !matches!(theme.as_str(), "dark" | "light") {
            return Err(ApiError::bad("Theme must be dark or light."));
        }
        next.theme = theme;
    }
    let mut store = state.store.write().unwrap();
    store.settings = next;
    store.save_settings();
    Ok(Json(settings_view(&store.settings)))
}

async fn list_models(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let settings = state.store.read().unwrap().settings.clone();
    match provider::list_models(&state.client, &settings).await {
        Ok(models) => Ok(Json(json!({ "models": models }))),
        Err(message) => Err(ApiError::bad(message)),
    }
}

#[derive(Deserialize)]
struct FsQuery {
    path: Option<String>,
}

async fn fs_list(
    State(_state): State<Arc<AppState>>,
    Query(query): Query<FsQuery>,
) -> ApiResult<Json<Value>> {
    let home = crate::store::home_dir().ok_or_else(|| ApiError::internal("Could not find your home folder."))?;
    let requested = query.path.unwrap_or_else(|| home.display().to_string());
    let expanded = expand_tilde(&requested);
    if !expanded.is_absolute() {
        return Err(ApiError::bad("Enter an absolute folder path."));
    }
    let canonical = fs::canonicalize(&expanded)
        .map_err(|_| ApiError::bad("That folder does not exist."))?;
    if !canonical.is_dir() {
        return Err(ApiError::bad("That path is not a folder."));
    }
    let mut dirs: Vec<Value> = Vec::new();
    if let Ok(entries) = fs::read_dir(&canonical) {
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        children.sort_by(|a, b| {
            let a = a.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
            let b = b.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
            a.cmp(&b)
        });
        for child in children {
            let name = child
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string();
            if name.starts_with('.') {
                continue;
            }
            dirs.push(json!({
                "name": name,
                "path": child.display().to_string(),
            }));
        }
    }
    let parent = canonical
        .parent()
        .map(|path| path.display().to_string());
    Ok(Json(json!({
        "path": canonical.display().to_string(),
        "parent": parent,
        "dirs": dirs,
        "home": home.display().to_string(),
    })))
}

#[derive(Deserialize)]
struct DiffQuery {
    scope: Option<String>,
}

fn parse_scope(scope: &str) -> ApiResult<&str> {
    match scope {
        "unstaged" | "staged" => Ok(scope),
        _ => Err(ApiError::bad("Unknown diff scope. Use unstaged or staged.")),
    }
}

async fn project_diff(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<DiffQuery>,
) -> ApiResult<Json<git::DiffResult>> {
    let path = project_path(&state, &id)?;
    let scope = parse_scope(query.scope.as_deref().unwrap_or("unstaged"))?;
    git::diff(&path, scope)
        .map(Json)
        .map_err(ApiError::bad)
}

async fn project_git_summary(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<crate::models::GitSummary>> {
    let path = project_path(&state, &id)?;
    Ok(Json(git::summary(&path)))
}

#[derive(Deserialize)]
struct FilesPayload {
    files: Option<Vec<String>>,
}

async fn git_stage(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<FilesPayload>,
) -> ApiResult<Json<Value>> {
    let path = project_path(&state, &id)?;
    let message = git::stage(&path, payload.files).map_err(ApiError::bad)?;
    Ok(Json(json!({ "ok": true, "message": message })))
}

async fn git_unstage(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<FilesPayload>,
) -> ApiResult<Json<Value>> {
    let path = project_path(&state, &id)?;
    let message = git::unstage(&path, payload.files).map_err(ApiError::bad)?;
    Ok(Json(json!({ "ok": true, "message": message })))
}

#[derive(Deserialize)]
struct RevertPayload {
    file: String,
}

async fn git_revert(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<RevertPayload>,
) -> ApiResult<Json<Value>> {
    let path = project_path(&state, &id)?;
    let message = git::revert_file(&path, &payload.file).map_err(ApiError::bad)?;
    Ok(Json(json!({ "ok": true, "message": message })))
}

#[derive(Deserialize)]
struct CommitPayload {
    message: String,
    #[serde(default)]
    stage_all: bool,
}

async fn git_commit(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<CommitPayload>,
) -> ApiResult<Json<git::CommitResult>> {
    let path = project_path(&state, &id)?;
    let result = git::commit(&path, &payload.message, payload.stage_all).map_err(ApiError::bad)?;
    Ok(Json(result))
}

async fn git_init(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let path = project_path(&state, &id)?;
    let message = git::init(&path).map_err(ApiError::bad)?;
    Ok(Json(json!({ "ok": true, "message": message })))
}

#[derive(Deserialize)]
struct RunPayload {
    command: String,
    timeout_seconds: Option<u64>,
}

async fn run_manual_command(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<RunPayload>,
) -> ApiResult<Json<Value>> {
    let path = project_path(&state, &id)?;
    let command = payload.command.trim().to_string();
    if command.is_empty() {
        return Err(ApiError::bad("Enter a command first."));
    }
    let args = json!({
        "command": command,
        "timeout_seconds": payload.timeout_seconds.unwrap_or(120),
    });
    let outcome = tools::execute("run_command", &args, &path, &CancellationToken::new()).await;
    Ok(Json(json!({
        "ok": outcome.status == ToolStatus::Done,
        "output": outcome.output,
        "duration_ms": outcome.duration_ms,
    })))
}

async fn open_project(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let path = project_path(&state, &id)?;
    if !path.is_dir() {
        return Err(ApiError::bad("The project folder is no longer available."));
    }
    let path_string = path.display().to_string();
    let result = tokio::task::spawn_blocking(move || -> Result<(), String> {
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut command = std::process::Command::new("open");
            command.arg(&path_string);
            command
        };
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut command = std::process::Command::new("explorer");
            command.arg(&path_string);
            command
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut command = {
            let mut command = std::process::Command::new("xdg-open");
            command.arg(&path_string);
            command
        };
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Could not open the folder: {error}"))
    })
    .await
    .map_err(|_| ApiError::internal("Could not open the folder."))?;
    result.map_err(ApiError::internal)?;
    Ok(Json(json!({ "ok": true })))
}

