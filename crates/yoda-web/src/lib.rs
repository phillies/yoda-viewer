#![cfg(feature = "server")]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Query};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dioxus_server::{DioxusRouterExt, FullstackState, ServeConfig};
use serde::{Deserialize, Serialize};
use tower_http::trace::TraceLayer;
use yoda_app::AppServices;
use yoda_app::RepositoryBackedAppServices;
use yoda_config::{
    CLI_USAGE, CliCommand, YoDaSettings, YoDaSettingsOverrides, parse_cli_args,
};
use yoda_core::{LabelObject, RenderOptions, render_labels_to_svg};
use yoda_data::{
    ClassIndex, DatasetRepository, DatasetStats, FlatIndex, FlatNode, LabelEdit,
    LocalDatasetRepository, NodeKind, RefreshStats, RepositoryError, ReviewList,
    SidecarSummary, Stamp, TreeNode, extract_class_ids, map_image_to_label_path,
    record_edit, record_review, review_status, scan_dataset_tree, sidecar_summary,
};
use yoda_ui::{PAN_ZOOM_SCRIPT, RootApp};

const FALLBACK_CSS: &str = r#"
:root {
        color-scheme: dark;
        --bg: #11161c;
        --panel: #19222b;
        --panel-2: #202c38;
        --line: #344557;
        --text: #ecf3f8;
        --muted: #94a6b8;
        --accent: #e25d3f;
        --accent-soft: rgba(226, 93, 63, 0.15);
}
* { box-sizing: border-box; }
html, body { margin: 0; min-height: 100%; background: radial-gradient(circle at top, #1a2430, #0d1217 58%); color: var(--text); font-family: "Segoe UI", sans-serif; }
body { overflow: hidden; }
a { color: inherit; text-decoration: none; }
.shell { display: grid; grid-template-columns: 320px minmax(0, 1fr) 320px; height: 100vh; }
.panel { background: rgba(25, 34, 43, 0.92); border-right: 1px solid var(--line); min-height: 0; overflow: auto; }
.panel.right { border-right: none; border-left: 1px solid var(--line); }
.section-title { padding: 16px 18px 10px; font-size: 11px; letter-spacing: 0.18em; text-transform: uppercase; color: var(--muted); }
.tree { padding: 0 12px 16px; }
.tree details { margin-bottom: 6px; }
.tree summary { cursor: pointer; list-style: none; display: flex; align-items: center; gap: 8px; padding: 8px 10px; border-radius: 10px; }
.tree summary::-webkit-details-marker { display: none; }
.tree a, .tree .folder { display: flex; align-items: center; gap: 8px; padding: 8px 10px; border-radius: 10px; color: inherit; }
.tree a:hover, .tree summary:hover { background: rgba(255,255,255,0.04); }
.tree a.selected { background: var(--accent-soft); border: 1px solid rgba(226, 93, 63, 0.35); }
.tree-children { margin-left: 18px; }
.icon { width: 16px; height: 16px; display: inline-flex; align-items: center; justify-content: center; color: var(--muted); flex: none; }
.content { display: flex; flex-direction: column; min-width: 0; min-height: 0; }
.toolbar { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; padding: 16px 18px; border-bottom: 1px solid var(--line); background: rgba(17, 22, 28, 0.72); }
.pill { padding: 8px 12px; border-radius: 999px; border: 1px solid var(--line); background: rgba(255,255,255,0.03); font-size: 12px; }
.message { margin: 14px 18px 0; padding: 10px 12px; border-radius: 12px; font-size: 13px; }
.message.warn { background: rgba(255, 180, 84, 0.12); border: 1px solid rgba(255, 180, 84, 0.25); color: #ffd08a; }
.message.error { background: rgba(255, 88, 88, 0.12); border: 1px solid rgba(255, 88, 88, 0.2); color: #ffb0b0; }
.message.review ul { margin: 6px 0 0; padding-left: 18px; }
button.pill, label.pill { color: inherit; font: inherit; cursor: pointer; }
button.pill:hover, label.pill:hover { background: rgba(255,255,255,0.08); }
.message.review li { white-space: pre-wrap; overflow-wrap: anywhere; }
.viewport-wrap { flex: 1; overflow: auto; padding: 18px; }
.viewport { min-height: 100%; border: 1px solid var(--line); border-radius: 22px; background: linear-gradient(180deg, rgba(255,255,255,0.02), rgba(255,255,255,0.01)); display: flex; align-items: center; justify-content: center; padding: 18px; overflow: hidden; }
.canvas-stage { transform-origin: top left; will-change: transform; }
.canvas { position: relative; display: inline-block; line-height: 0; }
.canvas img.main-image { display: block; max-width: min(100%, 1100px); max-height: calc(100vh - 220px); border-radius: 18px; box-shadow: 0 30px 80px rgba(0,0,0,0.45); }
.canvas img.overlay-image { position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; }
.status { display: flex; gap: 12px; flex-wrap: wrap; padding: 12px 16px; border-top: 1px solid var(--line); color: var(--muted); font-size: 12px; background: rgba(17, 22, 28, 0.75); }
.empty { max-width: 420px; text-align: center; color: var(--muted); }
.legend, .objects { padding: 0 12px 18px; }
.legend-item, .object-item { display: flex; align-items: center; gap: 10px; padding: 10px 12px; margin-bottom: 8px; border-radius: 14px; background: rgba(255,255,255,0.03); }
.swatch { width: 12px; height: 12px; border-radius: 999px; flex: none; }
.grow { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.meta { color: var(--muted); font-size: 12px; }
@media (max-width: 1100px) {
    .shell { grid-template-columns: 260px minmax(0, 1fr); grid-template-rows: minmax(0, 1fr) 280px; }
    .panel.right { grid-column: 1 / span 2; border-left: none; border-top: 1px solid var(--line); }
}
@media (max-width: 860px) {
    body { overflow: auto; }
    .shell { display: block; height: auto; }
    .panel, .panel.right { border: none; border-bottom: 1px solid var(--line); }
}
"#;

/// Load/reset buttons for the review list on the server-rendered page.
const FALLBACK_REVIEW_SCRIPT: &str = r#"
function yodaReviewFailed(response) {
  return response.json().then(
    (body) => alert(body.message || response.statusText),
    () => alert(response.statusText));
}
function yodaUploadReview(input) {
  const file = input.files && input.files[0];
  if (!file) return;
  input.value = '';
  fetch('/api/review?name=' + encodeURIComponent(file.name), {
    method: 'PUT', headers: { 'Content-Type': 'text/csv' }, body: file,
  }).then((response) => response.ok ? location.assign('/') : yodaReviewFailed(response))
    .catch((error) => alert(error));
}
function yodaClearReview() {
  fetch('/api/review', { method: 'DELETE' })
    .then((response) => response.ok ? location.reload() : yodaReviewFailed(response))
    .catch((error) => alert(error));
}
"#;

/// Maximum number of review CSV warnings logged individually or sent to the UI.
const MAX_REVIEW_WARNINGS: usize = 20;
/// Upper bound for an uploaded review CSV (axum's default limit is 2 MiB).
const MAX_REVIEW_UPLOAD_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct BackendState {
    /// Repository for the full dataset (labels at their mirrored location).
    repository: LocalDatasetRepository,
    image_root: PathBuf,
    view: RwLock<DatasetView>,
    /// `YODA_SIDECARS`: read and write `<label>.meta.json` sidecars.
    sidecars: bool,
    /// `YODA_REVIEWER`, recorded in the sidecar changelog.
    reviewer: Option<String>,
}

/// What the UI currently browses: the full dataset or a review list. A review
/// list can be set at startup (`--review-csv`) or uploaded and cleared at runtime.
#[derive(Debug)]
struct DatasetView {
    /// Tree and class index served to the UI.
    active: IndexedTree,
    review: Option<ActiveReview>,
    /// The full-dataset tree, set aside while a review list is active. `None`
    /// if the server started with a review CSV and was not reset since.
    parked_full: Option<IndexedTree>,
}

#[derive(Debug)]
struct IndexedTree {
    flat_index: Arc<FlatIndex>,
    class_index: ClassIndex,
    /// Dataset-relative image path → sidecar `review.status` (sidecars only).
    statuses: HashMap<String, String>,
}

#[derive(Debug)]
struct ActiveReview {
    list: Arc<ReviewList>,
    /// Repository that reads labels from the paths given in the review CSV.
    repository: LocalDatasetRepository,
}

impl IndexedTree {
    fn full_dataset(image_root: &Path, label_root: &Path, sidecars: bool) -> Self {
        let flat_index = scan_dataset_tree(image_root);
        let class_index =
            ClassIndex::load_or_build(image_root, label_root, &flat_index);
        let statuses =
            full_dataset_statuses(&flat_index, image_root, label_root, sidecars);
        tracing::info!(
            node_count = flat_index.nodes.len(),
            image_count = flat_index.image_count,
            class_index_entries = class_index.entries.len(),
            review_statuses = statuses.len(),
            "dataset tree ready"
        );
        Self { flat_index: Arc::new(flat_index), class_index, statuses }
    }
}

/// `review.status` of every image with a sidecar; empty with sidecars off.
fn load_statuses(
    sidecars: bool,
    labels: impl Iterator<Item = (String, PathBuf)>,
) -> HashMap<String, String> {
    if !sidecars {
        return HashMap::new();
    }
    // shortcut: reads one sidecar per image, sequentially; parallelize like the
    // class index if startup gets slow on large datasets.
    labels.filter_map(|(image, label)| Some((image, review_status(&label)?))).collect()
}

fn full_dataset_statuses(
    flat_index: &FlatIndex,
    image_root: &Path,
    label_root: &Path,
    sidecars: bool,
) -> HashMap<String, String> {
    load_statuses(
        sidecars,
        flat_index.nodes.iter().filter(|node| node.kind == NodeKind::Image).filter_map(
            |node| {
                let image = image_root.join(&node.path);
                let label =
                    map_image_to_label_path(&image, image_root, label_root).ok()?;
                Some((node.path.clone(), label))
            },
        ),
    )
}

fn review_list_statuses(list: &ReviewList, sidecars: bool) -> HashMap<String, String> {
    load_statuses(
        sidecars,
        list.entries
            .iter()
            .map(|entry| (entry.image_path.clone(), entry.label_abs.clone())),
    )
}

impl ActiveReview {
    /// Build the review list's tree and class index (reads its label files).
    fn build(
        list: ReviewList,
        base: &LocalDatasetRepository,
        sidecars: bool,
    ) -> (IndexedTree, Self) {
        let tree = IndexedTree {
            flat_index: Arc::new(list.flat_index()),
            class_index: list.class_index(),
            statuses: review_list_statuses(&list, sidecars),
        };
        let repository = base.clone().with_label_overrides(list.label_overrides());
        (tree, Self { list: Arc::new(list), repository })
    }
}

impl DatasetView {
    fn repository<'a>(
        &'a self,
        base: &'a LocalDatasetRepository,
    ) -> &'a LocalDatasetRepository {
        self.review.as_ref().map_or(base, |review| &review.repository)
    }

    /// The loaded trees that show an image's label file: the active one, and
    /// the parked full dataset if `mirrored`, i.e. the review CSV did not point
    /// the label somewhere else. A full dataset that is not loaded right now
    /// reads the change from disk when it is built (the SQLite class cache is
    /// keyed by label mtime/size).
    fn trees_with_label(
        &mut self,
        mirrored: bool,
    ) -> impl Iterator<Item = &mut IndexedTree> {
        let parked = match self.review {
            Some(_) if mirrored => self.parked_full.as_mut(),
            _ => None,
        };
        std::iter::once(&mut self.active).chain(parked)
    }
}

impl BackendState {
    pub fn from_settings(mut settings: YoDaSettings) -> Result<Self, ApiError> {
        let image_root = canonical_dir(&settings.image_base_path)?;
        settings.image_base_path = image_root.clone();
        if settings.label_base_path.exists() {
            settings.label_base_path = canonical_dir(&settings.label_base_path)?;
        }
        let label_root = settings.label_base_path.clone();
        let review_csv = settings.review_csv.clone();
        let (sidecars, reviewer) = (settings.sidecars, settings.reviewer.clone());
        let repository = LocalDatasetRepository::new(settings);

        let view = match review_csv {
            Some(csv_path) => {
                let list = ReviewList::load(&csv_path, &image_root, &label_root)
                    .map_err(|error| ApiError::bad_request(error.to_string()))?;
                log_review_list(&list);
                let (active, review) = ActiveReview::build(list, &repository, sidecars);
                DatasetView { active, review: Some(review), parked_full: None }
            }
            None => DatasetView {
                active: IndexedTree::full_dataset(&image_root, &label_root, sidecars),
                review: None,
                parked_full: None,
            },
        };

        Ok(Self { repository, image_root, view: RwLock::new(view), sidecars, reviewer })
    }

    fn stamp(&self) -> Stamp<'_> {
        Stamp { now: unix_now(), reviewer: self.reviewer.as_deref() }
    }

    /// The labels of an image as the UI receives them, with its sidecar.
    fn labels_response(
        &self,
        loaded: yoda_app::LoadedImage,
        image_rel: String,
        sidecar_error: Option<String>,
    ) -> LabelsResponse {
        let sidecar = self.sidecars.then(|| SidecarSummary {
            warning: sidecar_error,
            ..sidecar_summary(&loaded.label_path)
        });
        LabelsResponse {
            image_path: loaded.image_path.to_string_lossy().into_owned(),
            label_path: loaded.label_path.to_string_lossy().into_owned(),
            width: loaded.image_dimensions.width,
            height: loaded.image_dimensions.height,
            labels: loaded.labels,
            image_rel,
            visit_started: unix_now(),
            sidecar,
        }
    }

    fn read_view(&self) -> RwLockReadGuard<'_, DatasetView> {
        self.view.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_view(&self) -> RwLockWriteGuard<'_, DatasetView> {
        self.view.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Rescan the image tree and re-sync the class index with the label files.
    fn refresh_index(&self) -> RefreshStats {
        let flat = Arc::new(scan_dataset_tree(&self.image_root));
        let mut guard = self.write_view();
        let view = &mut *guard;
        if let Some(review) = &view.review {
            // A review list's tree is fixed by its CSV: re-read its label files
            // and rescan the full dataset when the list is cleared.
            view.active.class_index = review.list.class_index();
            view.active.statuses = review_list_statuses(&review.list, self.sidecars);
            view.parked_full = None;
            let total = view.active.class_index.entries.len();
            return RefreshStats { total, rescanned: total, removed: 0 };
        }
        let stats = view.active.class_index.refresh(
            &self.image_root,
            self.repository.label_root(),
            &flat,
        );
        view.active.statuses = full_dataset_statuses(
            &flat,
            &self.image_root,
            self.repository.label_root(),
            self.sidecars,
        );
        view.active.flat_index = flat;
        stats
    }

    /// Services that read labels the way the active view does.
    fn services(&self) -> RepositoryBackedAppServices<LocalDatasetRepository> {
        RepositoryBackedAppServices::new(
            self.read_view().repository(&self.repository).clone(),
        )
    }

    fn review_list(&self) -> Option<Arc<ReviewList>> {
        self.read_view().review.as_ref().map(|review| Arc::clone(&review.list))
    }

    /// Show only the images of `list`, replacing any previous review list.
    fn activate_review(&self, list: ReviewList) -> Arc<ReviewList> {
        log_review_list(&list);
        let (tree, review) = ActiveReview::build(list, &self.repository, self.sidecars);
        let list = Arc::clone(&review.list);

        let mut view = self.write_view();
        let previous = std::mem::replace(&mut view.active, tree);
        if view.review.is_none() {
            view.parked_full = Some(previous);
        }
        view.review = Some(review);
        list
    }

    /// Go back to showing the full dataset.
    fn clear_review(&self) {
        {
            let mut view = self.write_view();
            if view.review.is_none() {
                return;
            }
            if let Some(full) = view.parked_full.take() {
                view.active = full;
                view.review = None;
                tracing::info!("review list cleared; showing the full dataset");
                return;
            }
        }

        // Started with a review CSV: scan the full dataset once, without
        // blocking other requests while it runs.
        let full = IndexedTree::full_dataset(
            &self.image_root,
            self.repository.label_root(),
            self.sidecars,
        );
        let mut view = self.write_view();
        if view.review.take().is_some() {
            view.active = full;
            view.parked_full = None;
            tracing::info!("review list cleared; showing the full dataset");
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct PathQuery {
    path: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ImagePathQuery {
    image_path: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ViewerQuery {
    image_path: Option<String>,
}

#[derive(Debug, Clone)]
struct FallbackViewerState {
    tree_html: String,
    review_badge: Option<String>,
    review_html: String,
    image_src: Option<String>,
    overlay_src: Option<String>,
    image_name: String,
    dimensions_text: String,
    object_count: usize,
    class_legend_html: String,
    object_list_html: String,
    status_message: Option<String>,
    error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveLabelsRequest {
    pub labels: Vec<LabelObject>,
    /// What changed, for the sidecar changelog.
    #[serde(default)]
    pub edit: Option<LabelEdit>,
    /// `visit_started` of the label load this edit belongs to.
    #[serde(default)]
    pub visit_started: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeNodesResponse {
    pub nodes: Vec<TreeNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageMetadataResponse {
    pub image_path: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelsResponse {
    pub image_path: String,
    pub label_path: String,
    pub width: u32,
    pub height: u32,
    pub labels: Vec<LabelObject>,
    /// Dataset-relative image path (the tree's key).
    #[serde(default)]
    pub image_rel: String,
    /// Server time (unix seconds) the labels were loaded at, i.e. when the
    /// image visit started. The UI sends it back with its edits.
    #[serde(default)]
    pub visit_started: u64,
    /// The image's sidecar; `None` when sidecars are switched off.
    #[serde(default)]
    pub sidecar: Option<SidecarSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewStatusResponse {
    /// Dataset-relative image path → sidecar `review.status` of the current
    /// image set; `None` when sidecars are switched off.
    pub statuses: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkReviewedRequest {
    /// `visit_started` of the label load; `seconds_spent` counts from it.
    pub visit_started: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkReviewedResponse {
    pub image_rel: String,
    pub status: String,
    pub seconds_spent: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassMapResponse {
    pub class_map: std::collections::HashMap<u32, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorMapResponse {
    pub color_map: std::collections::HashMap<u32, [u8; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeStatusResponse {
    pub node_count: usize,
    pub image_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlatIndexResponse {
    pub nodes: Arc<[FlatNode]>,
    pub image_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewResponse {
    /// `true` when the server only shows the images from a review CSV.
    pub enabled: bool,
    /// File name of the review CSV.
    pub source: Option<String>,
    /// Listed images in CSV order.
    pub entries: Vec<ReviewEntryResponse>,
    /// Total number of problems found while reading the CSV (mostly skipped rows).
    #[serde(default)]
    pub warning_count: usize,
    /// The first few of those problems.
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ReviewUploadQuery {
    /// File name of the uploaded CSV, shown in the UI.
    name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewEntryResponse {
    /// Dataset-relative image path (same key as the flat tree index).
    pub image_path: String,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassIndexResponse {
    pub entries: std::collections::HashMap<String, Vec<u32>>,
    pub all_class_ids: Vec<u32>,
}

#[derive(Debug, Clone, Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", message)
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorBody { code: self.code, message: self.message }))
            .into_response()
    }
}

impl From<std::io::Error> for ApiError {
    fn from(error: std::io::Error) -> Self {
        ApiError::internal(error.to_string())
    }
}

impl From<yoda_app::AppError> for ApiError {
    fn from(error: yoda_app::AppError) -> Self {
        match error {
            yoda_app::AppError::Repository(error) => error.into(),
            error => ApiError::internal(error.to_string()),
        }
    }
}

impl From<RepositoryError> for ApiError {
    fn from(error: RepositoryError) -> Self {
        match error {
            RepositoryError::Label(error) => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_label_file",
                format!("label file cannot be read, so YoDa will not save it: {error}"),
            ),
            error => ApiError::internal(error.to_string()),
        }
    }
}

pub fn build_router(settings: YoDaSettings) -> Result<Router, ApiError> {
    let public_dir = ensure_public_dir()?;
    let state = Arc::new(BackendState::from_settings(settings)?);
    let has_client_assets = log_public_assets_state(&public_dir);

    if has_client_assets {
        Ok(Router::<FullstackState>::new()
            .nest("/api", api_router::<FullstackState>(state.clone()))
            .layer(TraceLayer::new_for_http())
            .serve_dioxus_application(ServeConfig::new(), RootApp))
    } else {
        Ok(Router::new()
            .nest("/api", api_router::<()>(state.clone()))
            .route("/", get(render_fallback_viewer))
            .route("/favicon.ico", get(favicon))
            .layer(Extension(state))
            .layer(TraceLayer::new_for_http()))
    }
}

/// Blocking entrypoint used by the `yoda-web` and `yoda-viewer` binaries:
/// parse command-line arguments, build a Tokio runtime and run the server
/// until shutdown.
pub fn run() -> anyhow::Result<()> {
    let mut args = std::env::args();
    let program = args
        .next()
        .as_deref()
        .and_then(|arg0| Path::new(arg0).file_name()?.to_str().map(str::to_owned))
        .unwrap_or_else(|| String::from("yoda-web"));
    let overrides = match parse_cli_args(args)? {
        CliCommand::Help => {
            println!("Usage: {program} [OPTIONS]\n\n{CLI_USAGE}");
            return Ok(());
        }
        CliCommand::Run(overrides) => overrides,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(serve(overrides))
}

/// Initialise tracing, resolve settings and a free port, then serve the app.
///
/// `overrides` (e.g. from command-line arguments) take precedence over the
/// `YODA_*` environment variables.
pub async fn serve(overrides: YoDaSettingsOverrides) -> anyhow::Result<()> {
    use anyhow::Context;
    use tracing_subscriber::EnvFilter;

    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(env_filter).try_init();

    let cli_address = dioxus_cli_config::fullstack_address_or_localhost();
    let mut settings =
        YoDaSettings::from_env().unwrap_or_default().with_overrides(overrides);
    let host = settings.host.clone().unwrap_or_else(|| cli_address.ip().to_string());
    let requested_port = std::env::var("YODA_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(cli_address.port());
    let port = choose_port(&host, requested_port)?;
    settings.host = Some(host.clone());
    settings.port = port;
    if port != requested_port {
        tracing::warn!(
            host = %host,
            requested_port,
            selected_port = port,
            "requested yoda-web port was busy; using next available port"
        );
    }
    tracing::info!(
        host = %host,
        port,
        image_root = %settings.image_base_path.display(),
        label_root = %settings.label_base_path.display(),
        class_info = %display_optional_path(settings.class_info.as_deref()),
        color_map = %display_optional_path(settings.color_map.as_deref()),
        review_csv = %display_optional_path(settings.review_csv.as_deref()),
        "starting yoda-web server"
    );
    let router = build_router(settings)
        .map_err(|error| anyhow::anyhow!("build yoda-web router: {error:?}"))?;
    let listener = tokio::net::TcpListener::bind((host.as_str(), port))
        .await
        .with_context(|| format!("bind yoda-web listener on {host}:{port}"))?;

    axum::serve(listener, router.into_make_service())
        .await
        .context("run yoda-web server")?;

    Ok(())
}

fn log_review_list(review: &ReviewList) {
    let source = review.source.display();
    for warning in review.warnings.iter().take(MAX_REVIEW_WARNINGS) {
        tracing::warn!(review_csv = %source, "{warning}");
    }
    if review.warnings.len() > MAX_REVIEW_WARNINGS {
        tracing::warn!(
            review_csv = %source,
            "... {} more skipped rows not shown",
            review.warnings.len() - MAX_REVIEW_WARNINGS
        );
    }
    tracing::info!(
        review_csv = %source,
        image_count = review.entries.len(),
        warning_count = review.warnings.len(),
        "review list loaded; only the listed images will be shown"
    );
}

fn display_optional_path(path: Option<&Path>) -> String {
    path.map(|path| path.display().to_string())
        .unwrap_or_else(|| String::from("<none>"))
}

fn choose_port(host: &str, requested_port: u16) -> anyhow::Result<u16> {
    use std::net::TcpListener;

    if std::env::var("YODA_PORT").is_ok() {
        return Ok(requested_port);
    }

    for port in requested_port..requested_port.saturating_add(20) {
        if TcpListener::bind((host, port)).is_ok() {
            return Ok(port);
        }
    }

    anyhow::bail!(
        "no available port found for host {host} in range {}..{}",
        requested_port,
        requested_port.saturating_add(20)
    )
}

pub fn build_api_router(settings: YoDaSettings) -> Result<Router, ApiError> {
    let state = Arc::new(BackendState::from_settings(settings)?);
    Ok(Router::<FullstackState>::new()
        .nest("/api", api_router::<FullstackState>(state))
        .serve_api_application(ServeConfig::new(), RootApp))
}

fn api_router<S>(state: Arc<BackendState>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    Router::new()
        .route("/health", get(health))
        .route("/tree", get(list_tree))
        .route("/tree/children", get(list_children))
        .route("/tree/status", get(tree_status))
        .route("/tree/flat", get(tree_flat))
        .route("/image", get(image_bytes))
        .route("/image/thumbnail", get(image_thumbnail))
        .route("/stats", get(stats_handler))
        .route("/image/metadata", get(image_metadata))
        .route("/labels", get(load_labels).put(save_labels))
        .route("/class-map", get(class_map))
        .route("/color-map", get(color_map))
        .route("/class-index", get(class_index_handler))
        .route(
            "/review",
            get(review_handler)
                .put(upload_review)
                .delete(clear_review)
                .layer(DefaultBodyLimit::max(MAX_REVIEW_UPLOAD_BYTES)),
        )
        .route("/index/refresh", post(refresh_index_handler))
        .route("/review-status", get(review_statuses_handler))
        .route("/review-status/done", post(mark_reviewed))
        .layer(Extension(state))
}

fn ensure_public_dir() -> Result<PathBuf, ApiError> {
    let executable = std::env::current_exe()?;
    let Some(parent) = executable.parent() else {
        return Err(ApiError::internal("unable to determine executable directory"));
    };

    let public_dir = parent.join("public");
    fs::create_dir_all(&public_dir)?;
    Ok(public_dir)
}

fn log_public_assets_state(public_dir: &Path) -> bool {
    let has_client_assets = public_dir.join("index.html").is_file()
        || fs::read_dir(public_dir).ok().into_iter().flatten().flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                return fs::read_dir(&path).ok().into_iter().flatten().flatten().any(
                    |nested| {
                        nested
                            .path()
                            .extension()
                            .and_then(|extension| extension.to_str())
                            .is_some_and(|extension| {
                                matches!(extension, "js" | "mjs" | "wasm")
                            })
                    },
                );
            }

            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| matches!(extension, "js" | "mjs" | "wasm"))
        });

    if has_client_assets {
        tracing::info!(public_dir = %public_dir.display(), "detected Dioxus client assets");
    } else {
        tracing::warn!(
            public_dir = %public_dir.display(),
            "no Dioxus client assets found; the browser page will render server-side HTML but will not hydrate without a built web bundle"
        );
    }

    has_client_assets
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: String::from("ok"),
        version: String::from(env!("CARGO_PKG_VERSION")),
    })
}

async fn list_tree(
    Extension(state): Extension<Arc<BackendState>>,
) -> Result<Json<TreeNodesResponse>, ApiError> {
    tracing::info!(image_root = %state.image_root.display(), "listing dataset root");
    Ok(Json(TreeNodesResponse { nodes: state.repository.list_root_nodes()? }))
}

async fn list_children(
    Extension(state): Extension<Arc<BackendState>>,
    Query(query): Query<PathQuery>,
) -> Result<Json<TreeNodesResponse>, ApiError> {
    let path = resolve_path(&state.image_root, &query.path)?;
    if !path.is_dir() {
        return Err(ApiError::not_found(format!(
            "directory not found: {}",
            path.display()
        )));
    }

    tracing::info!(path = %path.display(), "expanding dataset directory");

    Ok(Json(TreeNodesResponse { nodes: state.repository.expand_directory(&path)? }))
}

async fn tree_status(
    Extension(state): Extension<Arc<BackendState>>,
) -> Json<TreeStatusResponse> {
    let view = state.read_view();
    Json(TreeStatusResponse {
        node_count: view.active.flat_index.nodes.len(),
        image_count: view.active.flat_index.image_count,
    })
}

async fn tree_flat(
    Extension(state): Extension<Arc<BackendState>>,
) -> Json<FlatIndexResponse> {
    let view = state.read_view();
    Json(FlatIndexResponse {
        nodes: Arc::clone(&view.active.flat_index.nodes),
        image_count: view.active.flat_index.image_count,
    })
}

async fn image_metadata(
    Extension(state): Extension<Arc<BackendState>>,
    Query(query): Query<ImagePathQuery>,
) -> Result<Json<ImageMetadataResponse>, ApiError> {
    let image_path = resolve_path(&state.image_root, &query.image_path)?;
    ensure_file(&image_path)?;
    let (width, height) = state.repository.image_dimensions(&image_path)?;

    Ok(Json(ImageMetadataResponse {
        image_path: image_path.to_string_lossy().into_owned(),
        width,
        height,
    }))
}

fn file_etag(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let nanos =
        meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("\"{:x}-{:x}\"", meta.len(), nanos))
}

fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag))
}

fn cached_response(
    headers: &HeaderMap,
    etag: Option<String>,
    content_type: &'static str,
    body: impl FnOnce() -> Result<Vec<u8>, ApiError>,
) -> Result<Response, ApiError> {
    let etag_value = etag.as_deref().and_then(|e| HeaderValue::from_str(e).ok());
    if let Some(etag) = &etag
        && not_modified(headers, etag)
    {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        if let Some(value) = etag_value {
            response.headers_mut().insert(header::ETAG, value);
        }
        return Ok(response);
    }
    let mut response =
        ([(header::CONTENT_TYPE, HeaderValue::from_static(content_type))], body()?)
            .into_response();
    if let Some(value) = etag_value {
        response.headers_mut().insert(header::ETAG, value);
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
    }
    Ok(response)
}

#[derive(Debug, Clone, Deserialize)]
struct ThumbnailQuery {
    image_path: String,
    size: Option<u32>,
}

async fn image_thumbnail(
    Extension(state): Extension<Arc<BackendState>>,
    headers: HeaderMap,
    Query(query): Query<ThumbnailQuery>,
) -> Result<Response, ApiError> {
    let image_path = resolve_path(&state.image_root, &query.image_path)?;
    if !is_image_path(&image_path) {
        return Err(ApiError::bad_request("unsupported image extension"));
    }
    ensure_file(&image_path)?;
    let size = query.size.unwrap_or(160).clamp(32, 512);
    let etag = file_etag(&image_path)
        .map(|e| format!("{}-t{size}\"", e.trim_end_matches('"')));
    cached_response(&headers, etag, "image/jpeg", || {
        state.repository.thumbnail_bytes(&image_path, size).map_err(ApiError::from)
    })
}

async fn stats_handler(
    Extension(state): Extension<Arc<BackendState>>,
) -> Result<Json<DatasetStats>, ApiError> {
    Ok(Json(state.read_view().active.class_index.stats()))
}

async fn image_bytes(
    Extension(state): Extension<Arc<BackendState>>,
    headers: HeaderMap,
    Query(query): Query<ImagePathQuery>,
) -> Result<Response, ApiError> {
    let image_path = resolve_path(&state.image_root, &query.image_path)?;
    if !is_image_path(&image_path) {
        return Err(ApiError::bad_request(format!(
            "unsupported image extension: {}",
            image_path.display()
        )));
    }
    ensure_file(&image_path)?;
    let content_type = mime_type_for_image(&image_path);
    cached_response(&headers, file_etag(&image_path), content_type, || {
        Ok(state.repository.image_bytes(&image_path)?)
    })
}

async fn load_labels(
    Extension(state): Extension<Arc<BackendState>>,
    Query(query): Query<ImagePathQuery>,
) -> Result<Json<LabelsResponse>, ApiError> {
    let image_path = resolve_path(&state.image_root, &query.image_path)?;
    ensure_file(&image_path)?;
    tracing::info!(image_path = %image_path.display(), "loading image labels");
    let services = state.services();
    let loaded = services.load_image(&image_path)?;
    let image_rel = dataset_relative_path(&state.image_root, &image_path);
    Ok(Json(state.labels_response(loaded, image_rel, None)))
}

async fn save_labels(
    Extension(state): Extension<Arc<BackendState>>,
    Query(query): Query<ImagePathQuery>,
    Json(payload): Json<SaveLabelsRequest>,
) -> Result<Json<LabelsResponse>, ApiError> {
    let image_path = resolve_path(&state.image_root, &query.image_path)?;
    ensure_file(&image_path)?;
    tracing::info!(image_path = %image_path.display(), label_count = payload.labels.len(), "persisting image labels");
    let image_rel = dataset_relative_path(&state.image_root, &image_path);

    // Hold the lock for the whole save so the review list cannot be swapped
    // between choosing the label file and updating the class index.
    let (services, sidecar_error) = {
        let mut view = state.write_view();
        let repository = view.repository(&state.repository).clone();
        let mirrored = uses_mirrored_label(&repository, &state.image_root, &image_path);
        let label_path = repository.label_path_for_image(&image_path)?;
        let label_existed = label_path.exists();
        let services = RepositoryBackedAppServices::new(repository);
        services.persist_labels(&image_path, &payload.labels)?;
        // The label is saved first; a sidecar that fails only produces a warning.
        let sidecar = match (state.sidecars, payload.edit, payload.visit_started) {
            (true, Some(edit), Some(visit_started)) => Some(record_edit(
                &label_path,
                &image_rel,
                label_existed,
                visit_started,
                edit,
                state.stamp(),
            )),
            _ => None,
        };
        let class_ids = extract_class_ids(&payload.labels);
        let status = sidecar.as_ref().and_then(|result| result.as_ref().ok());
        for tree in view.trees_with_label(mirrored) {
            tree.class_index.update_entry(&image_rel, &label_path, class_ids.clone());
            if let Some(status) = status {
                tree.statuses.insert(image_rel.clone(), status.clone());
            }
        }
        let sidecar_error = sidecar.and_then(Result::err).map(|error| {
            tracing::warn!(%error, "label saved, sidecar not updated");
            error.to_string()
        });
        (services, sidecar_error)
    };

    let loaded = services.load_image(&image_path)?;
    Ok(Json(state.labels_response(loaded, image_rel, sidecar_error)))
}

async fn review_statuses_handler(
    Extension(state): Extension<Arc<BackendState>>,
) -> Json<ReviewStatusResponse> {
    let statuses = state.sidecars.then(|| state.read_view().active.statuses.clone());
    Json(ReviewStatusResponse { statuses })
}

/// Mark an image reviewed in its sidecar (`review.status = "done"`).
async fn mark_reviewed(
    Extension(state): Extension<Arc<BackendState>>,
    Query(query): Query<ImagePathQuery>,
    Json(payload): Json<MarkReviewedRequest>,
) -> Result<Json<MarkReviewedResponse>, ApiError> {
    if !state.sidecars {
        return Err(ApiError::bad_request("sidecars are switched off (YODA_SIDECARS)"));
    }
    let image_path = resolve_path(&state.image_root, &query.image_path)?;
    ensure_file(&image_path)?;
    let image_rel = dataset_relative_path(&state.image_root, &image_path);

    let mut view = state.write_view();
    let repository = view.repository(&state.repository).clone();
    let mirrored = uses_mirrored_label(&repository, &state.image_root, &image_path);
    let label_path = repository.label_path_for_image(&image_path)?;
    let seconds_spent =
        record_review(&label_path, &image_rel, payload.visit_started, state.stamp())
            .map_err(|error| {
                ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "sidecar_error",
                    error.to_string(),
                )
            })?;
    let status = String::from("done");
    for tree in view.trees_with_label(mirrored) {
        tree.statuses.insert(image_rel.clone(), status.clone());
    }
    tracing::info!(image = %image_rel, seconds_spent, "image marked reviewed");
    Ok(Json(MarkReviewedResponse { image_rel, status, seconds_spent }))
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

async fn class_map(
    Extension(state): Extension<Arc<BackendState>>,
) -> Result<Json<ClassMapResponse>, ApiError> {
    let services = state.services();
    Ok(Json(ClassMapResponse { class_map: services.load_class_map()? }))
}

async fn color_map(
    Extension(state): Extension<Arc<BackendState>>,
) -> Result<Json<ColorMapResponse>, ApiError> {
    let tuples = state.repository.color_map()?;
    let color_map =
        tuples.into_iter().map(|(class_id, (r, g, b))| (class_id, [r, g, b])).collect();

    Ok(Json(ColorMapResponse { color_map }))
}

async fn refresh_index_handler(
    Extension(state): Extension<Arc<BackendState>>,
) -> Result<Json<RefreshStats>, ApiError> {
    let stats = run_blocking(move || Ok(state.refresh_index())).await?;
    tracing::info!(?stats, "index refreshed");
    Ok(Json(stats))
}

async fn class_index_handler(
    Extension(state): Extension<Arc<BackendState>>,
) -> Result<Json<ClassIndexResponse>, ApiError> {
    let view = state.read_view();
    let index = &view.active.class_index;
    let all_class_ids = index.all_class_ids().into_iter().collect();
    Ok(Json(ClassIndexResponse { entries: index.entries.clone(), all_class_ids }))
}

async fn review_handler(
    Extension(state): Extension<Arc<BackendState>>,
) -> Json<ReviewResponse> {
    Json(review_response(state.review_list().as_deref()))
}

/// Replace the active review list with the uploaded CSV (the request body).
async fn upload_review(
    Extension(state): Extension<Arc<BackendState>>,
    Query(query): Query<ReviewUploadQuery>,
    body: Bytes,
) -> Result<Json<ReviewResponse>, ApiError> {
    let name = query
        .name
        .as_deref()
        .and_then(|name| Path::new(name).file_name())
        .map_or_else(|| PathBuf::from("uploaded.csv"), PathBuf::from);
    run_blocking(move || {
        let list = ReviewList::from_reader(
            &name,
            body.as_ref(),
            &state.image_root,
            state.repository.label_root(),
        )
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let list = state.activate_review(list);
        Ok(Json(review_response(Some(&list))))
    })
    .await
}

/// Drop the active review list and show the full dataset again.
async fn clear_review(
    Extension(state): Extension<Arc<BackendState>>,
) -> Result<Json<ReviewResponse>, ApiError> {
    run_blocking(move || {
        state.clear_review();
        Ok(Json(review_response(None)))
    })
    .await
}

/// Run file-system heavy work (CSV parsing, label and dataset scans) off the
/// async runtime.
async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        ApiError::internal(format!("background task failed: {error}"))
    })?
}

fn review_response(review: Option<&ReviewList>) -> ReviewResponse {
    let Some(review) = review else {
        return ReviewResponse {
            enabled: false,
            source: None,
            entries: Vec::new(),
            warning_count: 0,
            warnings: Vec::new(),
        };
    };
    ReviewResponse {
        enabled: true,
        source: review
            .source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        entries: review
            .entries
            .iter()
            .map(|entry| ReviewEntryResponse {
                image_path: entry.image_path.clone(),
                issues: entry.issues.clone(),
            })
            .collect(),
        warning_count: review.warnings.len(),
        warnings: review.warnings.iter().take(MAX_REVIEW_WARNINGS).cloned().collect(),
    }
}

/// Whether the full (non-review) dataset would read the same label file for
/// this image, i.e. the review CSV did not point it somewhere else.
fn uses_mirrored_label(
    repository: &LocalDatasetRepository,
    image_root: &Path,
    image_path: &Path,
) -> bool {
    let actual = repository.label_path_for_image(image_path);
    let mirrored =
        map_image_to_label_path(image_path, image_root, repository.label_root());
    matches!((actual, mirrored), (Ok(actual), Ok(mirrored)) if actual == mirrored)
}

async fn render_fallback_viewer(
    Extension(state): Extension<Arc<BackendState>>,
    Query(query): Query<ViewerQuery>,
) -> Result<Response, ApiError> {
    let view = build_fallback_view(&state, query.image_path.as_deref())?;
    let html = render_fallback_html(&view);

    Ok((
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"))],
        html,
    )
        .into_response())
}

async fn favicon() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn build_fallback_view(
    state: &BackendState,
    requested_image: Option<&str>,
) -> Result<FallbackViewerState, ApiError> {
    // One consistent snapshot, even if the review list is swapped meanwhile.
    let (services, review_list, flat_index) = {
        let view = state.read_view();
        (
            RepositoryBackedAppServices::new(
                view.repository(&state.repository).clone(),
            ),
            view.review.as_ref().map(|review| Arc::clone(&review.list)),
            Arc::clone(&view.active.flat_index),
        )
    };
    let class_map = services.load_class_map()?;
    let color_map = state.repository.color_map()?;
    let review = review_list.as_deref();
    let selected_image_path = match (requested_image, review) {
        (Some(image_path), _) => Some(resolve_path(&state.image_root, image_path)?),
        (None, Some(review)) => {
            review.entries.first().map(|entry| entry.image_abs.clone())
        }
        (None, None) => find_first_image(&state.image_root)?,
    };

    let loaded = if let Some(image_path) = selected_image_path.as_deref() {
        tracing::info!(image_path = %image_path.display(), "rendering fallback web viewer image");
        Some(services.load_image(image_path)?)
    } else {
        None
    };

    let selected_rel = loaded
        .as_ref()
        .map(|loaded| dataset_relative_path(&state.image_root, &loaded.image_path));
    let (tree_html, review_badge, review_html) = match review {
        Some(review) => {
            let issues = review.issues_by_image();
            let selected_issues = selected_rel
                .as_deref()
                .and_then(|path| issues.get(path).copied())
                .unwrap_or_default();
            (
                render_flat_tree_html(&flat_index, selected_rel.as_deref(), &issues),
                Some(review_badge_text(review)),
                render_issues_html(selected_issues),
            )
        }
        None => (
            render_tree_html(
                &state.repository,
                &state.image_root,
                loaded.as_ref().map(|loaded| loaded.image_path.as_path()),
            )?,
            None,
            String::new(),
        ),
    };

    let (
        image_src,
        overlay_src,
        image_name,
        dimensions_text,
        object_count,
        class_legend_html,
        object_list_html,
        status_message,
    ) = if let Some(loaded) = loaded {
        let image_path = dataset_relative_path(&state.image_root, &loaded.image_path);
        let image_src =
            format!("/api/image?image_path={}", urlencoding::encode(&image_path));
        let visible_labels = loaded.labels.clone();
        let overlay_svg = render_labels_to_svg(
            &visible_labels,
            Some(&color_map),
            Some(&class_map),
            &RenderOptions {
                show_bbox: true,
                show_segmask: true,
                show_class_id: false,
                show_class_name: true,
                selected_index: None,
                image_width: loaded.image_dimensions.width,
            },
        );
        let overlay_src = Some(build_overlay_data_uri(
            loaded.image_dimensions.width,
            loaded.image_dimensions.height,
            &overlay_svg,
        ));
        let class_legend_html =
            render_class_legend_html(&visible_labels, &class_map, &color_map);
        let object_list_html =
            render_object_list_html(&visible_labels, &class_map, &color_map);

        (
            Some(image_src),
            overlay_src,
            loaded
                .image_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Unknown")
                .to_string(),
            format!(
                "{} x {}",
                loaded.image_dimensions.width, loaded.image_dimensions.height
            ),
            visible_labels.len(),
            class_legend_html,
            object_list_html,
            Some(String::from("Rendered from server-side fallback viewer")),
        )
    } else {
        (
            None,
            None,
            String::from("None"),
            String::from("-"),
            0,
            String::new(),
            String::new(),
            Some(String::from("No image found in dataset")),
        )
    };

    Ok(FallbackViewerState {
        tree_html,
        review_badge,
        review_html,
        image_src,
        overlay_src,
        image_name,
        dimensions_text,
        object_count,
        class_legend_html,
        object_list_html,
        status_message,
        error_message: None,
    })
}

const REVIEW_UPLOAD_HTML: &str = "<label class=\"pill\" title=\"Show only the images listed in a CSV (columns: image_path, label_path, issue)\">Load review CSV<input type=\"file\" accept=\".csv,text/csv\" hidden onchange=\"yodaUploadReview(this)\" /></label>";

fn render_fallback_html(view: &FallbackViewerState) -> String {
    let image_html = match (&view.image_src, &view.overlay_src) {
        (Some(image_src), Some(overlay_src)) => format!(
            "<div class=\"canvas-stage\" data-panzoom-stage=\"true\" data-image-key=\"{}\"><div class=\"canvas\"><img class=\"main-image\" src=\"{}\" alt=\"Selected dataset image\" /><img class=\"overlay-image\" src=\"{}\" alt=\"Label overlay\" /></div></div>",
            escape_attr(image_src),
            escape_attr(image_src),
            escape_attr(overlay_src),
        ),
        (Some(image_src), None) => format!(
            "<div class=\"canvas-stage\" data-panzoom-stage=\"true\" data-image-key=\"{}\"><div class=\"canvas\"><img class=\"main-image\" src=\"{}\" alt=\"Selected dataset image\" /></div></div>",
            escape_attr(image_src),
            escape_attr(image_src),
        ),
        _ => String::from(
            "<div class=\"empty\"><h2>Viewer Shell Ready</h2><p>Select an image from the dataset tree to render it on the server.</p></div>",
        ),
    };

    let status_html = view
        .status_message
        .as_ref()
        .map(|message| {
            format!("<div class=\"message warn\">{}</div>", escape_html(message))
        })
        .unwrap_or_default();
    let error_html = view
        .error_message
        .as_ref()
        .map(|message| {
            format!("<div class=\"message error\">{}</div>", escape_html(message))
        })
        .unwrap_or_default();
    let review_badge_html = match &view.review_badge {
        Some(badge) => format!(
            "<span class=\"pill\">{}</span>{REVIEW_UPLOAD_HTML}<button class=\"pill\" type=\"button\" onclick=\"yodaClearReview()\">Reset review list</button>",
            escape_html(badge)
        ),
        None => String::from(REVIEW_UPLOAD_HTML),
    };

    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\" /><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" /><title>YoDa Rust</title><style>{}</style><script>{}{}</script></head><body><main class=\"shell\"><aside class=\"panel\"><div class=\"section-title\">Dataset</div><div class=\"tree\">{}</div></aside><section class=\"content\"><div class=\"toolbar\"><span class=\"pill\">Server-rendered fallback</span><span class=\"pill\">Use dx serve for hydrated web UI</span>{}</div>{}{}{}<div class=\"viewport-wrap\"><div class=\"viewport\" data-panzoom-container=\"true\">{}</div></div><div class=\"status\"><span>Image: {}</span><span>Dimensions: {}</span><span>Objects: {}</span><span>Mode: Viewer</span></div></section><aside class=\"panel right\"><div class=\"section-title\">Classes</div><div class=\"legend\">{}</div><div class=\"section-title\">Objects</div><div class=\"objects\">{}</div></aside></main></body></html>",
        FALLBACK_CSS,
        PAN_ZOOM_SCRIPT,
        FALLBACK_REVIEW_SCRIPT,
        view.tree_html,
        review_badge_html,
        status_html,
        error_html,
        view.review_html,
        image_html,
        escape_html(&view.image_name),
        escape_html(&view.dimensions_text),
        view.object_count,
        view.class_legend_html,
        view.object_list_html,
    )
}

fn render_tree_html(
    repository: &LocalDatasetRepository,
    root: &Path,
    selected_image: Option<&Path>,
) -> Result<String, ApiError> {
    let mut html = String::new();
    for entry in sorted_entries(root)? {
        html.push_str(&render_tree_entry_html(
            repository,
            root,
            &entry,
            selected_image,
        )?);
    }
    Ok(html)
}

fn render_tree_entry_html(
    repository: &LocalDatasetRepository,
    root: &Path,
    path: &Path,
    selected_image: Option<&Path>,
) -> Result<String, ApiError> {
    let label =
        escape_html(path.file_name().and_then(|name| name.to_str()).unwrap_or("?"));

    if path.is_dir() {
        let mut children_html = String::new();
        for child in sorted_entries(path)? {
            children_html.push_str(&render_tree_entry_html(
                repository,
                root,
                &child,
                selected_image,
            )?);
        }

        return Ok(format!(
            "<details open><summary><span class=\"icon\">{}</span><span>{}</span></summary><div class=\"tree-children\">{}</div></details>",
            folder_icon_svg(),
            label,
            children_html,
        ));
    }

    if !is_image_path(path) {
        return Ok(String::new());
    }

    let image_path = dataset_relative_path(root, path);
    let href = format!("/?image_path={}", urlencoding::encode(&image_path));
    let class = if selected_image == Some(path) { "selected" } else { "" };

    let _ = repository;
    Ok(format!(
        "<a class=\"{}\" href=\"{}\"><span class=\"icon\">{}</span><span>{}</span></a>",
        class,
        escape_attr(&href),
        image_icon_svg(),
        label,
    ))
}

fn review_badge_text(review: &ReviewList) -> String {
    let file_name = review
        .source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let count = review.entries.len();
    let noun = if count == 1 { "image" } else { "images" };
    format!("Review list: {file_name} ({count} {noun})")
}

fn render_issues_html(issues: &[String]) -> String {
    if issues.is_empty() {
        return String::new();
    }
    let items = issues
        .iter()
        .map(|issue| format!("<li>{}</li>", escape_html(issue)))
        .collect::<String>();
    let title = if issues.len() == 1 { "Issue" } else { "Issues" };
    format!(
        "<div class=\"message warn review\"><strong>{title}</strong><ul>{items}</ul></div>"
    )
}

/// Render the tree from the in-memory flat index (used in review mode, where
/// the tree must contain only the listed images).
fn render_flat_tree_html(
    index: &FlatIndex,
    selected: Option<&str>,
    issues: &std::collections::HashMap<&str, &[String]>,
) -> String {
    fn render(
        parent: Option<u32>,
        children: &std::collections::HashMap<Option<u32>, Vec<&FlatNode>>,
        selected: Option<&str>,
        issues: &std::collections::HashMap<&str, &[String]>,
        html: &mut String,
    ) {
        for node in children.get(&parent).into_iter().flatten() {
            let label = escape_html(&node.name);
            match node.kind {
                NodeKind::Folder => {
                    html.push_str(&format!(
                        "<details open><summary><span class=\"icon\">{}</span><span>{}</span></summary><div class=\"tree-children\">",
                        folder_icon_svg(),
                        label,
                    ));
                    render(Some(node.id), children, selected, issues, html);
                    html.push_str("</div></details>");
                }
                NodeKind::Image => {
                    let href =
                        format!("/?image_path={}", urlencoding::encode(&node.path));
                    let class = if selected == Some(node.path.as_str()) {
                        "selected"
                    } else {
                        ""
                    };
                    let title = issues
                        .get(node.path.as_str())
                        .map(|issues| issues.join("\n"))
                        .unwrap_or_default();
                    html.push_str(&format!(
                        "<a class=\"{}\" href=\"{}\" title=\"{}\"><span class=\"icon\">{}</span><span>{}</span></a>",
                        class,
                        escape_attr(&href),
                        escape_attr(&title),
                        image_icon_svg(),
                        label,
                    ));
                }
            }
        }
    }

    let mut children: std::collections::HashMap<Option<u32>, Vec<&FlatNode>> =
        std::collections::HashMap::new();
    for node in index.nodes.iter() {
        children.entry(node.parent_id).or_default().push(node);
    }
    let mut html = String::new();
    render(None, &children, selected, issues, &mut html);
    html
}

fn render_class_legend_html(
    labels: &[LabelObject],
    class_map: &std::collections::HashMap<u32, String>,
    color_map: &std::collections::HashMap<u32, (u8, u8, u8)>,
) -> String {
    let mut seen = std::collections::BTreeSet::new();
    let mut html = String::new();
    for label in labels {
        if !seen.insert(label.class_id) {
            continue;
        }
        let class_name = class_map
            .get(&label.class_id)
            .cloned()
            .unwrap_or_else(|| format!("class {}", label.class_id));
        let (r, g, b) = color_map
            .get(&label.class_id)
            .copied()
            .unwrap_or_else(|| yoda_core::default_color_for_class(label.class_id));
        html.push_str(&format!(
            "<div class=\"legend-item\"><span class=\"swatch\" style=\"background: rgb({},{},{});\"></span><span class=\"grow\">{}</span><span class=\"meta\">#{}</span></div>",
            r,
            g,
            b,
            escape_html(&class_name),
            label.class_id,
        ));
    }
    html
}

fn render_object_list_html(
    labels: &[LabelObject],
    class_map: &std::collections::HashMap<u32, String>,
    color_map: &std::collections::HashMap<u32, (u8, u8, u8)>,
) -> String {
    let mut html = String::new();
    for label in labels {
        let class_name = class_map
            .get(&label.class_id)
            .cloned()
            .unwrap_or_else(|| format!("class {}", label.class_id));
        let (r, g, b) = color_map
            .get(&label.class_id)
            .copied()
            .unwrap_or_else(|| yoda_core::default_color_for_class(label.class_id));
        let object_kind = match label.label_type {
            yoda_core::LabelType::Bbox => "bbox",
            yoda_core::LabelType::Polygon => "polygon",
        };
        html.push_str(&format!(
            "<div class=\"object-item\"><span class=\"swatch\" style=\"background: rgb({},{},{});\"></span><span class=\"grow\">#{}</span><span class=\"grow\">{}</span><span class=\"meta\">{}</span></div>",
            r,
            g,
            b,
            label.index + 1,
            escape_html(&class_name),
            object_kind,
        ));
    }
    html
}

fn build_overlay_data_uri(width: u32, height: u32, inner_svg: &str) -> String {
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMinYMin meet\">{}</svg>",
        width, height, width, height, inner_svg,
    );
    format!("data:image/svg+xml;utf8,{}", urlencoding::encode(&svg))
}

fn sorted_entries(path: &Path) -> Result<Vec<PathBuf>, ApiError> {
    let entries = fs::read_dir(path)?;
    let mut items = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| !name.starts_with('.'))
                .unwrap_or(false)
        })
        .filter(|path| path.is_dir() || is_image_path(path))
        .collect::<Vec<_>>();

    items.sort_by(|left, right| {
        let left_key = (!left.is_dir(), lower_file_name(left));
        let right_key = (!right.is_dir(), lower_file_name(right));
        left_key.cmp(&right_key)
    });
    Ok(items)
}

fn find_first_image(root: &Path) -> Result<Option<PathBuf>, ApiError> {
    for entry in sorted_entries(root)? {
        if entry.is_dir() {
            if let Some(found) = find_first_image(&entry)? {
                return Ok(Some(found));
            }
        } else {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

fn is_image_path(path: &Path) -> bool {
    path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "bmp" | "webp"
        )
    })
}

fn lower_file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn dataset_relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => {
                Some(value.to_string_lossy().into_owned())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn folder_icon_svg() -> &'static str {
    "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M3 7.5a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z\" /></svg>"
}

fn image_icon_svg() -> &'static str {
    "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"4\" y=\"5\" width=\"16\" height=\"14\" rx=\"2\" /><circle cx=\"9\" cy=\"10\" r=\"1.5\" /><path d=\"m20 16-4.5-4.5L8 19\" /></svg>"
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn escape_attr(value: &str) -> String {
    escape_html(value)
}

fn resolve_path(root: &Path, raw_path: &str) -> Result<PathBuf, ApiError> {
    let candidate = if Path::new(raw_path).is_absolute() {
        PathBuf::from(raw_path)
    } else {
        root.join(raw_path)
    };

    let canonical = fs::canonicalize(&candidate).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found(format!("path not found: {}", candidate.display()))
        } else {
            ApiError::internal(error.to_string())
        }
    })?;

    if canonical.strip_prefix(root).is_err() {
        return Err(ApiError::forbidden(format!(
            "path is outside dataset root: {}",
            candidate.display()
        )));
    }

    Ok(canonical)
}

fn ensure_file(path: &Path) -> Result<(), ApiError> {
    if !path.is_file() {
        return Err(ApiError::not_found(format!("file not found: {}", path.display())));
    }

    Ok(())
}

fn canonical_dir(path: &Path) -> Result<PathBuf, ApiError> {
    let canonical = fs::canonicalize(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found(format!("directory not found: {}", path.display()))
        } else {
            ApiError::internal(error.to_string())
        }
    })?;
    if !canonical.is_dir() {
        return Err(ApiError::bad_request(format!(
            "expected directory path: {}",
            canonical.display()
        )));
    }
    Ok(canonical)
}

fn mime_type_for_image(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use tempfile::TempDir;
    use tower::util::ServiceExt;
    use yoda_config::YoDaSettings;
    use yoda_core::LabelObject;

    use super::{
        BackendState, ClassMapResponse, ColorMapResponse, FlatIndexResponse,
        HealthResponse, LabelsResponse, ReviewResponse, SaveLabelsRequest,
        TreeNodesResponse, build_api_router, build_fallback_view, render_fallback_html,
    };

    fn sample_dataset() -> TempDir {
        let temp = TempDir::new().expect("create temp dir");
        let image_dir = temp.path().join("images/train");
        let label_dir = temp.path().join("labels/train");
        std::fs::create_dir_all(&image_dir).expect("create image dir");
        std::fs::create_dir_all(&label_dir).expect("create label dir");

        let image = image::RgbImage::from_pixel(640, 480, image::Rgb([128, 128, 128]));
        image.save(image_dir.join("test1.jpg")).expect("save jpg");
        image.save(image_dir.join("test2.png")).expect("save png");
        std::fs::write(
            label_dir.join("test1.txt"),
            "0 0.1 0.2 0.3 0.2 0.3 0.8 0.1 0.8 0.05 0.5\n",
        )
        .expect("write labels");
        std::fs::write(label_dir.join("test2.txt"), "1 0.5 0.5 0.4 0.6\n")
            .expect("write labels");

        temp
    }

    fn settings_for(temp: &TempDir) -> YoDaSettings {
        YoDaSettings {
            image_base_path: temp.path().join("images"),
            label_base_path: temp.path().join("labels"),
            class_info: None,
            color_map: None,
            host: Some(String::from("127.0.0.1")),
            port: 8080,
            review_csv: None,
            sidecars: false,
            reviewer: None,
        }
    }

    #[tokio::test]
    async fn health_endpoint_returns_status() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body =
            to_bytes(response.into_body(), usize::MAX).await.expect("body bytes");
        let payload: HealthResponse =
            serde_json::from_slice(&body).expect("parse health");
        assert_eq!(payload.status, "ok");
    }

    #[tokio::test]
    async fn tree_endpoint_lists_root_nodes() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/tree")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body =
            to_bytes(response.into_body(), usize::MAX).await.expect("body bytes");
        let payload: TreeNodesResponse =
            serde_json::from_slice(&body).expect("parse tree");
        assert_eq!(payload.nodes.len(), 1);
        assert_eq!(payload.nodes[0].label, "train");
    }

    #[tokio::test]
    async fn labels_endpoint_loads_image_metadata_and_labels() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/labels?image_path=train/test1.jpg")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body =
            to_bytes(response.into_body(), usize::MAX).await.expect("body bytes");
        let payload: LabelsResponse =
            serde_json::from_slice(&body).expect("parse labels");
        assert_eq!(payload.width, 640);
        assert_eq!(payload.height, 480);
        assert_eq!(payload.labels.len(), 1);
    }

    #[tokio::test]
    async fn image_endpoint_supports_etag_revalidation() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let uri = "/api/image?image_path=train/test2.png";
        let first = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let etag = first.headers().get("etag").expect("etag").clone();
        let second = app
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("if-none-match", etag)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    }

    #[tokio::test]
    async fn thumbnail_endpoint_returns_small_jpeg_and_caches_it() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/image/thumbnail?image_path=train/test1.jpg&size=64")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body =
            to_bytes(response.into_body(), usize::MAX).await.expect("body bytes");
        let decoded = image::load_from_memory(&body).expect("decode thumbnail");
        assert_eq!(decoded.width(), 64);
        assert!(temp.path().join("labels/.yoda_thumbs").is_dir());
    }

    #[tokio::test]
    async fn stats_endpoint_counts_images_per_class() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/stats")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body =
            to_bytes(response.into_body(), usize::MAX).await.expect("body bytes");
        let stats: yoda_data::DatasetStats =
            serde_json::from_slice(&body).expect("parse stats");
        assert_eq!(stats.images, 2);
        assert_eq!(stats.images_per_class, vec![(0, 1), (1, 1)]);
    }

    #[tokio::test]
    async fn image_endpoint_returns_binary_image_bytes() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/image?image_path=train/test2.png")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").expect("content type"),
            "image/png"
        );
        let body =
            to_bytes(response.into_body(), usize::MAX).await.expect("body bytes");
        assert!(!body.is_empty());
    }

    #[tokio::test]
    async fn save_labels_endpoint_persists_updates() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let body = serde_json::to_vec(&SaveLabelsRequest {
            labels: vec![LabelObject {
                index: 0,
                class_id: 9,
                label_type: yoda_core::LabelType::Bbox,
                normalized_coords: vec![0.5, 0.5, 0.4, 0.6],
                pixel_points: vec![
                    yoda_core::Point::new(192.0, 96.0),
                    yoda_core::Point::new(448.0, 384.0),
                ],
                pixel_bbox: yoda_core::PixelBBox::new(192.0, 96.0, 256.0, 288.0),
                visible: true,
            }],
            edit: None,
            visit_started: None,
        })
        .expect("serialize body");

        let response = app
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/labels?image_path=train/test2.png")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let written =
            std::fs::read_to_string(temp.path().join("labels/train/test2.txt"))
                .expect("read labels");
        assert!(written.starts_with("9 "));
    }

    #[tokio::test]
    async fn class_and_color_map_endpoints_return_json() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");

        let class_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/class-map")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(class_response.status(), StatusCode::OK);
        let class_body =
            to_bytes(class_response.into_body(), usize::MAX).await.expect("body bytes");
        let classes: ClassMapResponse =
            serde_json::from_slice(&class_body).expect("parse class map");
        assert!(classes.class_map.is_empty());

        let color_response = app
            .oneshot(
                Request::builder()
                    .uri("/api/color-map")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(color_response.status(), StatusCode::OK);
        let color_body =
            to_bytes(color_response.into_body(), usize::MAX).await.expect("body bytes");
        let colors: ColorMapResponse =
            serde_json::from_slice(&color_body).expect("parse color map");
        assert!(colors.color_map.contains_key(&0));
    }

    #[tokio::test]
    async fn rejects_paths_outside_dataset_root() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        std::fs::write(temp.path().join("outside.jpg"), b"x")
            .expect("write outside file");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/image?image_path=../outside.jpg")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        app: &axum::Router,
        uri: &str,
    ) -> T {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK, "GET {uri}");
        let body =
            to_bytes(response.into_body(), usize::MAX).await.expect("body bytes");
        serde_json::from_slice(&body).expect("parse json")
    }

    /// Dataset with an extra unlisted image and a review CSV that uses the
    /// `images/` / `labels/` prefixed path style and a custom label location.
    fn review_dataset() -> (TempDir, YoDaSettings) {
        let temp = sample_dataset();
        let image = image::RgbImage::from_pixel(64, 48, image::Rgb([0, 0, 0]));
        std::fs::create_dir_all(temp.path().join("images/val")).expect("mkdir");
        image.save(temp.path().join("images/val/unlisted.jpg")).expect("save");
        std::fs::create_dir_all(temp.path().join("labels/review")).expect("mkdir");
        std::fs::write(
            temp.path().join("labels/review/test2.txt"),
            "5 0.5 0.5 0.2 0.2\n",
        )
        .expect("write custom label");
        let csv = temp.path().join("issues.csv");
        std::fs::write(
            &csv,
            "image_path,label_path,issue\n\
             images/train/test2.png,labels/review/test2.txt,\"[high] arm: degenerate polygon (fill 0.001, area 42 px2)\"\n\
             images/train/test1.jpg,labels/train/test1.txt,<b>needs check</b>\n\
             images/train/test2.png,labels/review/test2.txt,second issue\n",
        )
        .expect("write csv");
        let settings = YoDaSettings { review_csv: Some(csv), ..settings_for(&temp) };
        (temp, settings)
    }

    #[tokio::test]
    async fn review_mode_only_lists_csv_images_and_exposes_issues() {
        let (_temp, settings) = review_dataset();
        let app = build_api_router(settings).expect("build router");

        let flat: FlatIndexResponse = get_json(&app, "/api/tree/flat").await;
        let paths: Vec<&str> =
            flat.nodes.iter().map(|node| node.path.as_str()).collect();
        assert_eq!(paths, ["train", "train/test1.jpg", "train/test2.png"]);
        assert_eq!(flat.image_count, 2);

        let review: ReviewResponse = get_json(&app, "/api/review").await;
        assert!(review.enabled);
        assert_eq!(review.source.as_deref(), Some("issues.csv"));
        assert_eq!(review.entries.len(), 2);
        assert_eq!(review.entries[0].image_path, "train/test2.png");
        assert_eq!(
            review.entries[0].issues,
            [
                "[high] arm: degenerate polygon (fill 0.001, area 42 px2)",
                "second issue"
            ]
        );

        // Labels come from the label_path given in the CSV.
        let labels: LabelsResponse =
            get_json(&app, "/api/labels?image_path=train/test2.png").await;
        assert!(
            labels.label_path.ends_with("labels/review/test2.txt"),
            "{}",
            labels.label_path
        );
        assert_eq!(labels.labels.len(), 1);
        assert_eq!(labels.labels[0].class_id, 5);

        let index: super::ClassIndexResponse = get_json(&app, "/api/class-index").await;
        assert_eq!(index.entries.len(), 2);
        assert_eq!(index.entries["train/test2.png"], vec![5]);
    }

    #[tokio::test]
    async fn review_endpoint_is_disabled_without_csv() {
        let temp = sample_dataset();
        let app = build_api_router(settings_for(&temp)).expect("build router");
        let review: ReviewResponse = get_json(&app, "/api/review").await;
        assert!(!review.enabled);
        assert!(review.entries.is_empty());
    }

    #[tokio::test]
    async fn review_mode_save_keeps_full_class_index_cache() {
        let (temp, settings) = review_dataset();
        // The full-dataset class index as a normal start would build it.
        let read_cache = || {
            let images = temp.path().join("images");
            super::ClassIndex::load_or_build(
                &images,
                &temp.path().join("labels"),
                &super::scan_dataset_tree(&images),
            )
        };
        assert_eq!(read_cache().entries.len(), 3);

        let app = build_api_router(settings).expect("build review router");
        assert_eq!(
            read_cache().entries.len(),
            3,
            "starting in review mode must not prune the cache"
        );

        let save = |image_path: &'static str, class_id: u32| {
            let app = app.clone();
            async move {
                let body = serde_json::to_vec(&SaveLabelsRequest {
                    labels: vec![LabelObject {
                        index: 0,
                        class_id,
                        label_type: yoda_core::LabelType::Bbox,
                        normalized_coords: vec![0.5, 0.5, 0.4, 0.6],
                        pixel_points: Vec::new(),
                        pixel_bbox: yoda_core::PixelBBox::new(0.0, 0.0, 1.0, 1.0),
                        visible: true,
                    }],
                    edit: None,
                    visit_started: None,
                })
                .expect("serialize");
                let response = app
                    .oneshot(
                        Request::builder()
                            .method("PUT")
                            .uri(format!("/api/labels?image_path={image_path}"))
                            .header("content-type", "application/json")
                            .body(Body::from(body))
                            .expect("request"),
                    )
                    .await
                    .expect("response");
                assert_eq!(response.status(), StatusCode::OK);
            }
        };

        // Mirrored label path: the full index sees the new classes.
        save("train/test1.jpg", 7).await;
        let cache = read_cache();
        assert_eq!(cache.entries.len(), 3);
        assert_eq!(cache.entries["train/test1.jpg"], vec![7]);

        // Custom label path: written to the CSV's label file; the full cache
        // (which tracks labels/train/test2.txt) is left alone.
        save("train/test2.png", 8).await;
        let written =
            std::fs::read_to_string(temp.path().join("labels/review/test2.txt"))
                .expect("read custom label");
        assert!(written.starts_with("8 "), "{written}");
        let original =
            std::fs::read_to_string(temp.path().join("labels/train/test2.txt"))
                .expect("read mirrored label");
        assert!(original.starts_with("1 "), "{original}");
        let cache = read_cache();
        assert_eq!(cache.entries.len(), 3);
        assert_eq!(cache.entries["train/test2.png"], vec![1]);
    }

    async fn send_json(
        app: &axum::Router,
        method: &str,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.expect("body");
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    /// A save request with one bbox label of `class_id`.
    fn label_body(class_id: u32, edit: &str, visit_started: u64) -> serde_json::Value {
        serde_json::json!({
            "labels": [{
                "index": 0,
                "class_id": class_id,
                "label_type": "Bbox",
                "normalized_coords": [0.5, 0.5, 0.4, 0.6],
                "pixel_points": [],
                "pixel_bbox": {"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0},
                "visible": true
            }],
            "edit": edit,
            "visit_started": visit_started,
        })
    }

    fn read_json(path: &std::path::Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).expect("read"))
            .expect("json")
    }

    #[tokio::test]
    async fn sidecars_off_means_no_sidecar_access() {
        let temp = sample_dataset();
        let existing = temp.path().join("labels/train/test1.meta.json");
        let original = r#"{"review": {"status": "todo"}, "changelog": []}"#;
        std::fs::write(&existing, original).expect("write sidecar");
        let app = build_api_router(settings_for(&temp)).expect("build router");

        let loaded: super::LabelsResponse =
            get_json(&app, "/api/labels?image_path=train/test1.jpg").await;
        assert!(loaded.sidecar.is_none());
        let statuses: super::ReviewStatusResponse =
            get_json(&app, "/api/review-status").await;
        assert!(statuses.statuses.is_none());

        for uri in ["train/test1.jpg", "train/test2.png"] {
            let (status, _) = send_json(
                &app,
                "PUT",
                &format!("/api/labels?image_path={uri}"),
                label_body(4, "class_changed", 1),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
        }
        let (status, _) = send_json(
            &app,
            "POST",
            "/api/review-status/done?image_path=train/test1.jpg",
            serde_json::json!({"visit_started": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!temp.path().join("labels/train/test2.meta.json").exists());
        assert_eq!(std::fs::read_to_string(&existing).expect("read"), original);
    }

    #[tokio::test]
    async fn sidecar_records_edits_and_review() {
        let temp = sample_dataset();
        std::fs::write(
            temp.path().join("labels/train/test1.meta.json"),
            serde_json::json!({
                "schema_version": 1,
                "review": {"status": "todo", "reviewed_at": null, "seconds_spent": null},
                "changelog": [],
                "autolabel": {"instances": [
                    {"bbox": [0.05, 0.2, 0.3, 0.8], "bucket": "red", "p_correct": 0.4, "reasons": ["x"], "alt_class": null}
                ]}
            })
            .to_string(),
        )
        .expect("write sidecar");
        let settings = YoDaSettings {
            sidecars: true,
            reviewer: Some(String::from("anna")),
            ..settings_for(&temp)
        };
        let app = build_api_router(settings).expect("build router");

        let statuses: super::ReviewStatusResponse =
            get_json(&app, "/api/review-status").await;
        assert_eq!(
            statuses.statuses,
            Some([(String::from("train/test1.jpg"), String::from("todo"))].into())
        );
        let loaded: super::LabelsResponse =
            get_json(&app, "/api/labels?image_path=train/test1.jpg").await;
        assert_eq!(loaded.image_rel, "train/test1.jpg");
        assert_eq!(loaded.sidecar.expect("sidecar").hints.len(), 1);
        let visit = loaded.visit_started;

        // test2 has no sidecar yet: its first save creates one.
        let (status, body) = send_json(
            &app,
            "PUT",
            "/api/labels?image_path=train/test2.png",
            label_body(4, "class_changed", visit),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["sidecar"]["status"], "todo");
        let sidecar = temp.path().join("labels/train/test2.meta.json");
        let created = read_json(&sidecar);
        assert_eq!(created["source"]["type"], "unknown");
        assert_eq!(created["changelog"][0]["ops"]["class_changed"], 1);
        assert_eq!(created["changelog"][0]["user"], "anna");

        let (status, body) = send_json(
            &app,
            "POST",
            "/api/review-status/done?image_path=train/test2.png",
            serde_json::json!({"visit_started": visit}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["image_rel"], "train/test2.png");
        let statuses: super::ReviewStatusResponse =
            get_json(&app, "/api/review-status").await;
        assert_eq!(statuses.statuses.expect("sidecars on")["train/test2.png"], "done");
        let reviewed = read_json(&sidecar);
        assert_eq!(reviewed["review"]["status"], "done");
        assert_eq!(reviewed["changelog"][1]["action"], "reviewed");
    }

    #[tokio::test]
    async fn broken_sidecar_or_label_file_is_never_overwritten() {
        let temp = sample_dataset();
        let sidecar = temp.path().join("labels/train/test2.meta.json");
        std::fs::write(&sidecar, "{broken").expect("write sidecar");
        let app =
            build_api_router(YoDaSettings { sidecars: true, ..settings_for(&temp) })
                .expect("build router");

        // The label is still saved; the UI is told why the sidecar was not.
        let (status, body) = send_json(
            &app,
            "PUT",
            "/api/labels?image_path=train/test2.png",
            label_body(4, "deleted", 1),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["sidecar"]["warning"].is_string(), "{body}");
        let label = std::fs::read_to_string(temp.path().join("labels/train/test2.txt"))
            .expect("read label");
        assert!(label.starts_with("4 "));
        assert_eq!(std::fs::read_to_string(&sidecar).expect("read"), "{broken");

        let broken_label = temp.path().join("labels/train/test1.txt");
        std::fs::write(&broken_label, "0 0.1 nope\n").expect("write label");
        let uri = "/api/labels?image_path=train/test1.jpg";
        let (status, body) = send_json(&app, "GET", uri, serde_json::Value::Null).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let (status, _) = send_json(&app, "PUT", uri, label_body(1, "added", 1)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            std::fs::read_to_string(&broken_label).expect("read"),
            "0 0.1 nope\n"
        );
    }

    async fn send(
        app: &axum::Router,
        method: &str,
        uri: &str,
        body: impl Into<Body>,
    ) -> (StatusCode, axum::body::Bytes) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("content-type", "text/csv")
                    .body(body.into())
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = response.status();
        (status, to_bytes(response.into_body(), usize::MAX).await.expect("body"))
    }

    async fn tree_paths(app: &axum::Router) -> Vec<String> {
        let flat: FlatIndexResponse = get_json(app, "/api/tree/flat").await;
        flat.nodes.iter().map(|node| node.path.clone()).collect()
    }

    const FULL_TREE: [&str; 5] =
        ["train", "train/test1.jpg", "train/test2.png", "val", "val/unlisted.jpg"];

    #[tokio::test]
    async fn uploaded_review_csv_filters_tree_and_reset_restores_full_dataset() {
        let (temp, settings) = review_dataset();
        let csv = std::fs::read(settings.review_csv.as_ref().expect("csv"))
            .expect("read csv");
        let app = build_api_router(settings_for(&temp)).expect("build router");
        assert_eq!(tree_paths(&app).await, FULL_TREE);

        let mut upload = csv.clone();
        upload.extend_from_slice(b"images/nope.jpg,,missing image\n");
        let (status, body) =
            send(&app, "PUT", "/api/review?name=..%2Fsecret%2Fissues.csv", upload)
                .await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        let review: ReviewResponse = serde_json::from_slice(&body).expect("json");
        assert!(review.enabled);
        assert_eq!(review.source.as_deref(), Some("issues.csv"));
        assert_eq!(review.entries.len(), 2);
        assert_eq!(review.warning_count, 1);
        assert!(review.warnings[0].contains("nope.jpg"), "{:?}", review.warnings);
        let fetched: ReviewResponse = get_json(&app, "/api/review").await;
        assert_eq!(fetched.entries.len(), 2);

        assert_eq!(
            tree_paths(&app).await,
            ["train", "train/test1.jpg", "train/test2.png"]
        );
        let labels: LabelsResponse =
            get_json(&app, "/api/labels?image_path=train/test2.png").await;
        assert!(labels.label_path.ends_with("labels/review/test2.txt"));
        let index: super::ClassIndexResponse = get_json(&app, "/api/class-index").await;
        assert_eq!(index.entries.len(), 2);

        // A save made while reviewing must show up in the restored full index.
        let save = serde_json::to_vec(&SaveLabelsRequest {
            labels: vec![LabelObject {
                index: 0,
                class_id: 9,
                label_type: yoda_core::LabelType::Bbox,
                normalized_coords: vec![0.5, 0.5, 0.4, 0.6],
                pixel_points: Vec::new(),
                pixel_bbox: yoda_core::PixelBBox::new(0.0, 0.0, 1.0, 1.0),
                visible: true,
            }],
            edit: None,
            visit_started: None,
        })
        .expect("serialize");
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/labels?image_path=train/test1.jpg")
                    .header("content-type", "application/json")
                    .body(Body::from(save))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);

        let (status, body) = send(&app, "DELETE", "/api/review", Body::empty()).await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        let review: ReviewResponse = serde_json::from_slice(&body).expect("json");
        assert!(!review.enabled);
        assert!(!get_json::<ReviewResponse>(&app, "/api/review").await.enabled);

        assert_eq!(tree_paths(&app).await, FULL_TREE);
        let index: super::ClassIndexResponse = get_json(&app, "/api/class-index").await;
        assert_eq!(index.entries.len(), 3);
        assert_eq!(index.entries["train/test1.jpg"], vec![9]);
        let labels: LabelsResponse =
            get_json(&app, "/api/labels?image_path=train/test2.png").await;
        assert!(labels.label_path.ends_with("labels/train/test2.txt"));

        // Resetting again is a no-op.
        let (status, _) = send(&app, "DELETE", "/api/review", Body::empty()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(tree_paths(&app).await, FULL_TREE);
    }

    #[tokio::test]
    async fn reset_after_starting_with_review_csv_scans_full_dataset() {
        let (_temp, settings) = review_dataset();
        let app = build_api_router(settings).expect("build router");
        assert_eq!(tree_paths(&app).await.len(), 3);

        let (status, _) = send(&app, "DELETE", "/api/review", Body::empty()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(tree_paths(&app).await, FULL_TREE);
        let index: super::ClassIndexResponse = get_json(&app, "/api/class-index").await;
        assert_eq!(index.entries.len(), 3);
    }

    #[tokio::test]
    async fn invalid_upload_is_rejected_and_keeps_current_view() {
        let (_temp, settings) = review_dataset();
        let app = build_api_router(settings).expect("build router");

        let (status, body) =
            send(&app, "PUT", "/api/review?name=bad.csv", "path,issue\na.jpg,x\n")
                .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let error: serde_json::Value = serde_json::from_slice(&body).expect("json");
        let message = error["message"].as_str().expect("message");
        assert!(message.contains("image_path"), "{message}");

        let review: ReviewResponse = get_json(&app, "/api/review").await;
        assert_eq!(review.source.as_deref(), Some("issues.csv"));
        assert_eq!(tree_paths(&app).await.len(), 3);
    }

    #[test]
    fn fallback_page_offers_review_upload_and_reset() {
        let temp = sample_dataset();
        let state = BackendState::from_settings(settings_for(&temp)).expect("state");
        let html =
            render_fallback_html(&build_fallback_view(&state, None).expect("view"));
        assert!(html.contains("yodaUploadReview(this)"));
        assert!(!html.contains("yodaClearReview()\""));

        let (_temp, settings) = review_dataset();
        let state = BackendState::from_settings(settings).expect("state");
        let html =
            render_fallback_html(&build_fallback_view(&state, None).expect("view"));
        assert!(html.contains("onclick=\"yodaClearReview()\""));
    }

    #[test]
    fn review_mode_fallback_page_shows_only_listed_images_and_escaped_issues() {
        let (_temp, settings) = review_dataset();
        let state = BackendState::from_settings(settings).expect("state");

        let html =
            render_fallback_html(&build_fallback_view(&state, None).expect("view"));
        assert!(html.contains("Review list: issues.csv (2 images)"));
        assert!(!html.contains("unlisted.jpg"));
        assert!(html.contains("test1.jpg") && html.contains("test2.png"));
        // First CSV entry is opened by default, with its issues shown.
        assert!(html.contains("[high] arm: degenerate polygon"));
        assert!(html.contains("<li>second issue</li>"));

        let html = render_fallback_html(
            &build_fallback_view(&state, Some("train/test1.jpg")).expect("view"),
        );
        assert!(html.contains("&lt;b&gt;needs check&lt;/b&gt;"));
        assert!(!html.contains("<b>needs check</b>"));
    }

    #[test]
    fn invalid_review_csv_fails_startup_with_reason() {
        let temp = sample_dataset();
        let csv = temp.path().join("bad.csv");
        std::fs::write(&csv, "image_path\nnope/missing.jpg\n").expect("write csv");
        let error = BackendState::from_settings(YoDaSettings {
            review_csv: Some(csv),
            ..settings_for(&temp)
        })
        .expect_err("startup should fail");
        assert!(format!("{error:?}").contains("was not found"), "{error:?}");
    }
}
