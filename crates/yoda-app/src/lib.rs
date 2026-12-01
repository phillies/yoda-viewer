use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use yoda_core::{
    LabelError, LabelObject, LabelType, Point, create_label_from_pixels, delete_label,
};
use yoda_data::{
    DatasetRepository, FilterMode, InstanceHint, LabelEdit, RepositoryError,
};

/// Undo steps kept per image visit.
pub const UNDO_LIMIT: usize = 50;
/// A review hint matches a label whose box is this close, per normalized coordinate.
const HINT_BOX_TOLERANCE: f32 = 1e-4;

/// Which images to show by sidecar `review.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Todo,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InteractionMode {
    #[default]
    Edit,
    Draw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AccessMode {
    #[default]
    Locked,
    Unlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViewTransform {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for ViewTransform {
    fn default() -> Self {
        Self { zoom: 1.0, pan_x: 0.0, pan_y: 0.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageDimensions {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StatusMetadata {
    pub object_count: usize,
    pub status_text: Option<String>,
    pub error_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppState {
    pub current_labels: Vec<LabelObject>,
    pub current_label_path: Option<PathBuf>,
    pub current_image_path: Option<PathBuf>,
    pub image_dimensions: Option<ImageDimensions>,
    pub class_map: HashMap<u32, String>,
    pub hidden_classes: BTreeSet<u32>,
    pub selected_object_index: Option<usize>,
    pub interaction_mode: InteractionMode,
    pub drawing_vertices: Vec<Point>,
    pub drawing_class_id: u32,
    pub show_bbox: bool,
    pub show_segmask: bool,
    pub show_class_id: bool,
    pub show_class_name: bool,
    pub access_mode: AccessMode,
    pub view: ViewTransform,
    pub status: StatusMetadata,
    /// Classes to filter images by in the tree. Empty = no filter active.
    pub filter_classes: BTreeSet<u32>,
    /// Whether ALL or ANY of the selected filter classes must be present.
    pub filter_mode: FilterMode,
    /// Pre-fetched class index: dataset-relative path → list of class IDs.
    pub class_index: HashMap<String, Vec<u32>>,
    /// Server time (unix seconds) the open image was loaded at: its visit.
    pub visit_started: Option<u64>,
    /// Review hints from the open image's sidecar.
    pub hints: Vec<InstanceHint>,
    pub show_hints: bool,
    /// Dataset-relative path → sidecar `review.status` for the current image
    /// set. `None` when sidecars are switched off.
    pub review_statuses: Option<HashMap<String, String>>,
    pub status_filter: StatusFilter,
    /// Selected vertex of the selected polygon.
    pub selected_vertex: Option<usize>,
    /// Labels before each edit of the current visit, newest last.
    pub undo_stack: Vec<Vec<LabelObject>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            current_labels: Vec::new(),
            current_label_path: None,
            current_image_path: None,
            image_dimensions: None,
            class_map: HashMap::new(),
            hidden_classes: BTreeSet::new(),
            selected_object_index: None,
            interaction_mode: InteractionMode::Edit,
            drawing_vertices: Vec::new(),
            filter_classes: BTreeSet::new(),
            filter_mode: FilterMode::default(),
            class_index: HashMap::new(),
            visit_started: None,
            hints: Vec::new(),
            show_hints: true,
            review_statuses: None,
            status_filter: StatusFilter::default(),
            selected_vertex: None,
            undo_stack: Vec::new(),
            drawing_class_id: 0,
            show_bbox: false,
            show_segmask: true,
            show_class_id: false,
            show_class_name: false,
            access_mode: AccessMode::Locked,
            view: ViewTransform::default(),
            status: StatusMetadata {
                object_count: 0,
                status_text: Some(String::from("No image loaded")),
                error_text: None,
            },
        }
    }
}

impl AppState {
    pub fn is_locked(&self) -> bool {
        self.access_mode == AccessMode::Locked
    }

    pub fn can_edit(&self) -> bool {
        !self.is_locked()
    }

    pub fn visible_labels(&self) -> Vec<LabelObject> {
        self.current_labels
            .iter()
            .cloned()
            .map(|mut label| {
                label.visible =
                    label.visible && !self.hidden_classes.contains(&label.class_id);
                label
            })
            .collect()
    }

    pub fn delete_enabled(&self) -> bool {
        self.selected_object_index.is_some() && self.can_edit()
    }

    /// Whether the class or review-status filter hides any image.
    pub fn filter_active(&self) -> bool {
        !self.filter_classes.is_empty() || self.status_filter != StatusFilter::All
    }

    /// Whether an image passes the class filter and the review-status filter.
    pub fn image_matches_filter(&self, image_path: &str) -> bool {
        let classes_match = self.filter_classes.is_empty()
            || self.class_index.get(image_path).is_some_and(|ids| {
                match self.filter_mode {
                    FilterMode::Any => {
                        ids.iter().any(|id| self.filter_classes.contains(id))
                    }
                    FilterMode::All => {
                        self.filter_classes.iter().all(|id| ids.contains(id))
                    }
                }
            });
        let wanted = match self.status_filter {
            StatusFilter::All => return classes_match,
            StatusFilter::Todo => "todo",
            StatusFilter::Done => "done",
        };
        classes_match
            && self
                .review_statuses
                .as_ref()
                .and_then(|statuses| statuses.get(image_path))
                .is_some_and(|status| status == wanted)
    }

    /// `(done, todo + done)` over the current image set; `None` without sidecars.
    pub fn review_progress(&self) -> Option<(usize, usize)> {
        let statuses = self.review_statuses.as_ref()?;
        let count = |wanted: &str| statuses.values().filter(|s| *s == wanted).count();
        let done = count("done");
        Some((done, done + count("todo")))
    }

    /// The review hint of every current label, in label order.
    pub fn label_hints(&self) -> Vec<Option<&InstanceHint>> {
        match_hints(&self.current_labels, &self.hints)
    }
}

/// Give each label the first hint whose box equals the label's own
/// normalized box. New labels and labels with edited geometry get none.
pub fn match_hints<'a>(
    labels: &[LabelObject],
    hints: &'a [InstanceHint],
) -> Vec<Option<&'a InstanceHint>> {
    labels
        .iter()
        .map(|label| {
            let own = normalized_box(label);
            hints.iter().find(|hint| {
                hint.bbox
                    .iter()
                    .zip(own)
                    .all(|(a, b)| (a - b).abs() <= HINT_BOX_TOLERANCE)
            })
        })
        .collect()
}

/// `[x_min, y_min, x_max, y_max]` of a label, normalized.
fn normalized_box(label: &LabelObject) -> [f32; 4] {
    let coords = &label.normalized_coords;
    if label.label_type == LabelType::Bbox
        && let [cx, cy, w, h] = coords[..]
    {
        return [cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0];
    }
    let (mut min, mut max) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for (i, &value) in coords.iter().enumerate() {
        min[i % 2] = min[i % 2].min(value);
        max[i % 2] = max[i % 2].max(value);
    }
    [min[0], min[1], max[0], max[1]]
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadedImage {
    pub image_path: PathBuf,
    pub label_path: PathBuf,
    pub image_dimensions: ImageDimensions,
    pub labels: Vec<LabelObject>,
    /// Server time the image was loaded at (web UI only).
    pub visit_started: Option<u64>,
    /// Review hints from the image's sidecar (web UI only).
    pub hints: Vec<InstanceHint>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppEffect {
    PersistLabels { image_path: PathBuf, labels: Vec<LabelObject>, edit: LabelEdit },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOperation {
    EnterDrawMode,
    ChangeLabelClass,
    DeleteLabel,
    FinishDrawing,
    EditVertex,
    Undo,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppAction {
    ImageLoaded(LoadedImage),
    ImageCleared,
    ClassMapLoaded(HashMap<u32, String>),
    ToggleSegmask,
    ToggleBbox,
    ToggleClassId,
    ToggleClassName,
    SetAccessMode(AccessMode),
    SetInteractionMode(InteractionMode),
    SetClassVisibility {
        class_id: u32,
        visible: bool,
    },
    /// Show or hide every class (the class map's, the current image's and
    /// the class index's), so images opened later follow suit.
    SetAllClassesVisibility(bool),
    SetObjectVisibility {
        label_index: usize,
        visible: bool,
    },
    ToggleSelection {
        label_index: Option<usize>,
    },
    SelectLabel {
        label_index: Option<usize>,
    },
    SetDrawClassId(u32),
    AddDrawingVertex(Point),
    CancelDrawing,
    FinishDrawing,
    ChangeLabelClass {
        label_index: usize,
        class_id: u32,
    },
    DeleteSelectedLabel,
    DeleteLabel {
        label_index: usize,
    },
    SetZoom(f32),
    ZoomBy(f32),
    SetPan {
        x: f32,
        y: f32,
    },
    PanBy {
        dx: f32,
        dy: f32,
    },
    ResetView,
    ClassIndexLoaded(HashMap<String, Vec<u32>>),
    SetFilterClass {
        class_id: u32,
        selected: bool,
    },
    ClearClassFilter,
    SetFilterMode(FilterMode),
    /// Select the next (or previous) red, then yellow, hinted label.
    SelectFlagged {
        forward: bool,
    },
    ToggleHints,
    ReviewStatusesLoaded(Option<HashMap<String, String>>),
    ReviewStatusChanged {
        image_path: String,
        status: String,
    },
    SetStatusFilter(StatusFilter),
    SelectVertex(Option<usize>),
    /// Move a polygon vertex (pixel coordinates, clamped to the image).
    MoveVertex {
        label_index: usize,
        vertex: usize,
        point: Point,
    },
    /// Insert a polygon vertex at position `at` (before the vertex there).
    InsertVertex {
        label_index: usize,
        at: usize,
        point: Point,
    },
    /// Remove a polygon vertex; polygons keep at least 3.
    DeleteVertex {
        label_index: usize,
        vertex: usize,
    },
    /// Revert the last label edit of this visit.
    Undo,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActionResult {
    pub effects: Vec<AppEffect>,
    pub blocked: Option<EditOperation>,
}

impl ActionResult {
    const fn applied() -> Self {
        Self { effects: Vec::new(), blocked: None }
    }

    fn with_effect(effect: AppEffect) -> Self {
        Self { effects: vec![effect], blocked: None }
    }

    const fn blocked(operation: EditOperation) -> Self {
        Self { effects: Vec::new(), blocked: Some(operation) }
    }
}

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Repository(#[from] RepositoryError),
    #[error(transparent)]
    Label(#[from] LabelError),
    #[error("no image loaded")]
    NoImageLoaded,
}

pub trait AppServices {
    fn load_image(&self, image_path: &Path) -> Result<LoadedImage, AppError>;
    fn persist_labels(
        &self,
        image_path: &Path,
        labels: &[LabelObject],
    ) -> Result<(), AppError>;
    fn load_class_map(&self) -> Result<HashMap<u32, String>, AppError>;
}

#[derive(Debug, Clone)]
pub struct RepositoryBackedAppServices<R> {
    repository: R,
}

impl<R> RepositoryBackedAppServices<R> {
    pub fn new(repository: R) -> Self {
        Self { repository }
    }

    pub fn repository(&self) -> &R {
        &self.repository
    }
}

impl<R> AppServices for RepositoryBackedAppServices<R>
where
    R: DatasetRepository,
{
    fn load_image(&self, image_path: &Path) -> Result<LoadedImage, AppError> {
        let label_path = self.repository.label_path_for_image(image_path)?;
        let (width, height) = self.repository.image_dimensions(image_path)?;
        let labels = self.repository.load_labels(image_path)?;

        Ok(LoadedImage {
            image_path: image_path.to_path_buf(),
            label_path,
            image_dimensions: ImageDimensions { width, height },
            labels,
            visit_started: None,
            hints: Vec::new(),
        })
    }

    fn persist_labels(
        &self,
        image_path: &Path,
        labels: &[LabelObject],
    ) -> Result<(), AppError> {
        self.repository.save_labels(image_path, labels)?;
        Ok(())
    }

    fn load_class_map(&self) -> Result<HashMap<u32, String>, AppError> {
        Ok(self.repository.class_map()?)
    }
}

pub fn apply_action(
    state: &mut AppState,
    action: AppAction,
) -> Result<ActionResult, AppError> {
    let selected_before = state.selected_object_index;
    let undo_snapshot = matches!(
        action,
        AppAction::ChangeLabelClass { .. }
            | AppAction::DeleteSelectedLabel
            | AppAction::DeleteLabel { .. }
            | AppAction::FinishDrawing
            | AppAction::MoveVertex { .. }
            | AppAction::InsertVertex { .. }
            | AppAction::DeleteVertex { .. }
    )
    .then(|| state.current_labels.clone());

    let result = match action {
        AppAction::ImageLoaded(loaded) => {
            state.current_image_path = Some(loaded.image_path);
            state.current_label_path = Some(loaded.label_path);
            state.image_dimensions = Some(loaded.image_dimensions);
            state.current_labels = loaded.labels;
            state.visit_started = loaded.visit_started;
            state.hints = loaded.hints;
            state.undo_stack.clear();
            state.selected_object_index = None;
            state.interaction_mode = InteractionMode::Edit;
            state.drawing_vertices.clear();
            state.view = ViewTransform::default();
            state.status.status_text = Some(String::from("Image loaded"));
            state.status.error_text = None;
            sync_status(state);
            ActionResult::applied()
        }
        AppAction::ImageCleared => {
            state.current_labels.clear();
            state.hints.clear();
            state.visit_started = None;
            state.undo_stack.clear();
            state.current_label_path = None;
            state.current_image_path = None;
            state.image_dimensions = None;
            state.selected_object_index = None;
            state.drawing_vertices.clear();
            state.interaction_mode = InteractionMode::Edit;
            state.view = ViewTransform::default();
            state.status.status_text = Some(String::from("No image loaded"));
            state.status.error_text = None;
            sync_status(state);
            ActionResult::applied()
        }
        AppAction::ClassMapLoaded(class_map) => {
            state.class_map = class_map;
            if state.drawing_class_id == 0 && !state.class_map.is_empty() {
                state.drawing_class_id = *state.class_map.keys().min().unwrap_or(&0);
            }
            ActionResult::applied()
        }
        AppAction::ToggleSegmask => {
            state.show_segmask = !state.show_segmask;
            ActionResult::applied()
        }
        AppAction::ToggleBbox => {
            state.show_bbox = !state.show_bbox;
            ActionResult::applied()
        }
        AppAction::ToggleClassId => {
            state.show_class_id = !state.show_class_id;
            ActionResult::applied()
        }
        AppAction::ToggleClassName => {
            state.show_class_name = !state.show_class_name;
            ActionResult::applied()
        }
        AppAction::SetAccessMode(access_mode) => {
            state.access_mode = access_mode;
            if state.is_locked() && state.interaction_mode == InteractionMode::Draw {
                state.interaction_mode = InteractionMode::Edit;
                state.drawing_vertices.clear();
            }
            state.status.error_text = None;
            ActionResult::applied()
        }
        AppAction::SetInteractionMode(mode) => {
            if mode == InteractionMode::Draw && state.is_locked() {
                state.status.error_text = Some(String::from("Unlock editing to draw."));
                ActionResult::blocked(EditOperation::EnterDrawMode)
            } else {
                state.interaction_mode = mode;
                if mode == InteractionMode::Edit {
                    state.drawing_vertices.clear();
                }
                state.status.error_text = None;
                ActionResult::applied()
            }
        }
        AppAction::SetClassVisibility { class_id, visible } => {
            if visible {
                state.hidden_classes.remove(&class_id);
            } else {
                state.hidden_classes.insert(class_id);
            }
            ActionResult::applied()
        }
        AppAction::SetAllClassesVisibility(visible) => {
            if visible {
                state.hidden_classes.clear();
            } else {
                let known = state
                    .class_map
                    .keys()
                    .copied()
                    .chain(state.current_labels.iter().map(|label| label.class_id))
                    .chain(state.class_index.values().flatten().copied())
                    .collect::<Vec<_>>();
                state.hidden_classes.extend(known);
            }
            ActionResult::applied()
        }
        AppAction::SetObjectVisibility { label_index, visible } => {
            if let Some(label) =
                state.current_labels.iter_mut().find(|label| label.index == label_index)
            {
                label.visible = visible;
            }
            ActionResult::applied()
        }
        AppAction::ToggleSelection { label_index } => {
            state.selected_object_index =
                match (state.selected_object_index, label_index) {
                    (Some(current), Some(next)) if current == next => None,
                    (_, next) => next,
                };
            ActionResult::applied()
        }
        AppAction::SelectLabel { label_index } => {
            state.selected_object_index = label_index;
            ActionResult::applied()
        }
        AppAction::SetDrawClassId(class_id) => {
            state.drawing_class_id = class_id;
            ActionResult::applied()
        }
        AppAction::AddDrawingVertex(point) => {
            if state.interaction_mode == InteractionMode::Draw {
                state.drawing_vertices.push(point);
            }
            ActionResult::applied()
        }
        AppAction::CancelDrawing => {
            state.drawing_vertices.clear();
            state.selected_vertex = None;
            state.interaction_mode = InteractionMode::Edit;
            ActionResult::applied()
        }
        AppAction::FinishDrawing => finish_drawing(state)?,
        AppAction::ChangeLabelClass { label_index, class_id } => {
            change_label_class(state, label_index, class_id)
        }
        // The Delete key: removes the selected vertex if there is one,
        // otherwise the selected object.
        AppAction::DeleteSelectedLabel => {
            match (state.selected_object_index, state.selected_vertex) {
                (Some(label_index), Some(vertex)) => {
                    delete_vertex(state, label_index, vertex)?
                }
                (Some(label_index), None) => delete_label_by_index(state, label_index),
                (None, _) => ActionResult::applied(),
            }
        }
        AppAction::DeleteLabel { label_index } => {
            delete_label_by_index(state, label_index)
        }
        AppAction::SetZoom(zoom) => {
            state.view.zoom = zoom.max(0.01);
            ActionResult::applied()
        }
        AppAction::ZoomBy(factor) => {
            state.view.zoom = (state.view.zoom * factor).clamp(0.01, 50.0);
            ActionResult::applied()
        }
        AppAction::SetPan { x, y } => {
            state.view.pan_x = x;
            state.view.pan_y = y;
            ActionResult::applied()
        }
        AppAction::PanBy { dx, dy } => {
            state.view.pan_x += dx;
            state.view.pan_y += dy;
            ActionResult::applied()
        }
        AppAction::ResetView => {
            state.view = ViewTransform::default();
            ActionResult::applied()
        }
        AppAction::ClassIndexLoaded(entries) => {
            state.class_index = entries;
            ActionResult::applied()
        }
        AppAction::SetFilterClass { class_id, selected } => {
            if selected {
                state.filter_classes.insert(class_id);
            } else {
                state.filter_classes.remove(&class_id);
            }
            ActionResult::applied()
        }
        AppAction::ClearClassFilter => {
            state.filter_classes.clear();
            ActionResult::applied()
        }
        AppAction::SetFilterMode(mode) => {
            state.filter_mode = mode;
            ActionResult::applied()
        }
        AppAction::SelectFlagged { forward } => {
            select_flagged(state, forward);
            ActionResult::applied()
        }
        AppAction::ToggleHints => {
            state.show_hints = !state.show_hints;
            ActionResult::applied()
        }
        AppAction::ReviewStatusesLoaded(statuses) => {
            state.review_statuses = statuses;
            ActionResult::applied()
        }
        AppAction::ReviewStatusChanged { image_path, status } => {
            if let Some(statuses) = state.review_statuses.as_mut() {
                statuses.insert(image_path, status);
            }
            ActionResult::applied()
        }
        AppAction::SetStatusFilter(filter) => {
            state.status_filter = filter;
            ActionResult::applied()
        }
        AppAction::SelectVertex(vertex) => {
            state.selected_vertex = vertex;
            ActionResult::applied()
        }
        AppAction::MoveVertex { label_index, vertex, point } => {
            let point = clamp_to_image(state, point);
            edit_polygon(state, label_index, |points| {
                points.get_mut(vertex).map(|old| *old = point).is_some()
            })?
        }
        AppAction::InsertVertex { label_index, at, point } => {
            let point = clamp_to_image(state, point);
            let result = edit_polygon(state, label_index, |points| {
                let fits = at <= points.len();
                if fits {
                    points.insert(at, point);
                }
                fits
            })?;
            if !result.effects.is_empty() {
                state.selected_vertex = Some(at);
            }
            result
        }
        AppAction::DeleteVertex { label_index, vertex } => {
            delete_vertex(state, label_index, vertex)?
        }
        AppAction::Undo => undo(state),
    };

    let saved_edit = result.effects.iter().any(|effect| {
        matches!(effect, AppEffect::PersistLabels { edit, .. } if *edit != LabelEdit::Undone)
    });
    if let Some(labels) = undo_snapshot
        && saved_edit
    {
        state.undo_stack.push(labels);
        if state.undo_stack.len() > UNDO_LIMIT {
            state.undo_stack.remove(0);
        }
    }
    if state.selected_object_index != selected_before {
        state.selected_vertex = None;
    }
    sync_status(state);
    Ok(result)
}

fn clamp_to_image(state: &AppState, point: Point) -> Point {
    match state.image_dimensions {
        Some(dims) => Point::new(
            point.x.clamp(0.0, dims.width as f32),
            point.y.clamp(0.0, dims.height as f32),
        ),
        None => point,
    }
}

/// Change the vertices of a polygon label; `edit` returns `false` to leave it.
fn edit_polygon(
    state: &mut AppState,
    label_index: usize,
    edit: impl FnOnce(&mut Vec<Point>) -> bool,
) -> Result<ActionResult, AppError> {
    if state.is_locked() {
        state.status.error_text =
            Some(String::from("Unlock editing to edit vertices."));
        return Ok(ActionResult::blocked(EditOperation::EditVertex));
    }
    let Some(dims) = state.image_dimensions else {
        return Err(AppError::NoImageLoaded);
    };
    let Some(label) = state.current_labels.iter_mut().find(|label| {
        label.index == label_index && label.label_type == LabelType::Polygon
    }) else {
        return Ok(ActionResult::applied());
    };
    let mut points = label.pixel_points.clone();
    if !edit(&mut points) {
        return Ok(ActionResult::applied());
    }
    let pixels = points.iter().map(|point| (point.x, point.y)).collect::<Vec<_>>();
    let visible = label.visible;
    *label = create_label_from_pixels(
        &pixels,
        dims.width,
        dims.height,
        label.class_id,
        label.index,
    )?;
    label.visible = visible;
    state.status.error_text = None;
    Ok(save_effect_for_current_image(state, LabelEdit::GeometryChanged))
}

fn delete_vertex(
    state: &mut AppState,
    label_index: usize,
    vertex: usize,
) -> Result<ActionResult, AppError> {
    let mut too_few = false;
    let result = edit_polygon(state, label_index, |points| {
        too_few = points.len() <= 3;
        let removable = !too_few && vertex < points.len();
        if removable {
            points.remove(vertex);
        }
        removable
    })?;
    if too_few && result.blocked.is_none() {
        state.status.error_text =
            Some(String::from("A polygon needs at least 3 vertices."));
    } else if !result.effects.is_empty() {
        state.selected_vertex = None;
    }
    Ok(result)
}

fn undo(state: &mut AppState) -> ActionResult {
    if state.is_locked() {
        state.status.error_text = Some(String::from("Unlock editing to undo."));
        return ActionResult::blocked(EditOperation::Undo);
    }
    let Some(labels) = state.undo_stack.pop() else {
        return ActionResult::applied();
    };
    state.current_labels = labels;
    state.selected_object_index = None;
    state.status.error_text = None;
    save_effect_for_current_image(state, LabelEdit::Undone)
}

/// Select the next (or previous) flagged label: red ones first, then
/// yellow ones, each in label order, wrapping around.
fn select_flagged(state: &mut AppState, forward: bool) {
    let hints = state.label_hints();
    let flagged = ["red", "yellow"]
        .iter()
        .flat_map(|bucket| {
            state.current_labels.iter().zip(&hints).filter_map(move |(label, hint)| {
                hint.is_some_and(|hint| hint.bucket == *bucket).then_some(label.index)
            })
        })
        .collect::<Vec<_>>();
    let count = flagged.len();
    if count == 0 {
        return;
    }
    let position = state
        .selected_object_index
        .and_then(|selected| flagged.iter().position(|&index| index == selected));
    let next = match (position, forward) {
        (Some(position), true) => (position + 1) % count,
        (Some(position), false) => (position + count - 1) % count,
        (None, true) => 0,
        (None, false) => count - 1,
    };
    state.selected_object_index = Some(flagged[next]);
}

fn finish_drawing(state: &mut AppState) -> Result<ActionResult, AppError> {
    if state.is_locked() {
        state.status.error_text = Some(String::from("Unlock editing to add objects."));
        return Ok(ActionResult::blocked(EditOperation::FinishDrawing));
    }

    let Some(image_dimensions) = state.image_dimensions else {
        return Err(AppError::NoImageLoaded);
    };
    if state.drawing_vertices.len() < 3 {
        return Ok(ActionResult::applied());
    }

    let points = state
        .drawing_vertices
        .iter()
        .map(|point| (point.x, point.y))
        .collect::<Vec<_>>();
    let new_label = create_label_from_pixels(
        &points,
        image_dimensions.width,
        image_dimensions.height,
        state.drawing_class_id,
        state.current_labels.len(),
    )?;
    state.current_labels.push(new_label);
    state.drawing_vertices.clear();
    state.interaction_mode = InteractionMode::Edit;
    state.status.error_text = None;

    Ok(save_effect_for_current_image(state, LabelEdit::Added))
}

fn change_label_class(
    state: &mut AppState,
    label_index: usize,
    class_id: u32,
) -> ActionResult {
    if state.is_locked() {
        state.status.error_text =
            Some(String::from("Unlock editing to change classes."));
        return ActionResult::blocked(EditOperation::ChangeLabelClass);
    }

    if let Some(label) =
        state.current_labels.iter_mut().find(|label| label.index == label_index)
    {
        label.class_id = class_id;
    }
    state.status.error_text = None;
    save_effect_for_current_image(state, LabelEdit::ClassChanged)
}

fn delete_label_by_index(state: &mut AppState, label_index: usize) -> ActionResult {
    if state.is_locked() {
        state.status.error_text =
            Some(String::from("Unlock editing to delete objects."));
        return ActionResult::blocked(EditOperation::DeleteLabel);
    }

    state.current_labels = delete_label(&state.current_labels, label_index);
    if state.selected_object_index == Some(label_index) {
        state.selected_object_index = None;
    } else if let Some(selected_index) = state.selected_object_index {
        let valid_indices = state
            .current_labels
            .iter()
            .map(|label| label.index)
            .collect::<BTreeSet<_>>();
        if !valid_indices.contains(&selected_index) {
            state.selected_object_index = None;
        }
    }
    state.status.error_text = None;
    save_effect_for_current_image(state, LabelEdit::Deleted)
}

fn save_effect_for_current_image(state: &AppState, edit: LabelEdit) -> ActionResult {
    match &state.current_image_path {
        Some(image_path) => ActionResult::with_effect(AppEffect::PersistLabels {
            image_path: image_path.clone(),
            labels: state.current_labels.clone(),
            edit,
        }),
        None => ActionResult::applied(),
    }
}

fn sync_status(state: &mut AppState) {
    state.status.object_count = state.current_labels.len();
    if state.status.status_text.is_none() {
        state.status.status_text = Some(if state.current_image_path.is_some() {
            String::from("Image loaded")
        } else {
            String::from("No image loaded")
        });
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use tempfile::TempDir;
    use yoda_config::YoDaSettings;
    use yoda_data::LocalDatasetRepository;

    use std::collections::HashMap;

    use yoda_core::{LabelObject, LabelType, PixelBBox};
    use yoda_data::{InstanceHint, LabelEdit};

    use super::{
        AccessMode, ActionResult, AppAction, AppEffect, AppServices, AppState,
        EditOperation, ImageDimensions, InteractionMode, LoadedImage, Point,
        RepositoryBackedAppServices, StatusFilter, apply_action, match_hints,
    };

    fn sample_dataset() -> TempDir {
        let temp = TempDir::new().expect("create temp dir");
        let image_dir = temp.path().join("images/train");
        let label_dir = temp.path().join("labels/train");
        fs::create_dir_all(&image_dir).expect("create image dir");
        fs::create_dir_all(&label_dir).expect("create label dir");

        let image = image::RgbImage::from_pixel(640, 480, image::Rgb([128, 128, 128]));
        image.save(image_dir.join("test1.jpg")).expect("save jpg");
        image.save(image_dir.join("test2.png")).expect("save png");
        fs::write(
            label_dir.join("test1.txt"),
            "0 0.1 0.2 0.3 0.2 0.3 0.8 0.1 0.8 0.05 0.5\n2 0.5 0.5 0.7 0.5 0.7 0.9 0.5 0.9\n",
        )
        .expect("write labels");
        fs::write(label_dir.join("test2.txt"), "1 0.5 0.5 0.4 0.6\n")
            .expect("write labels");

        temp
    }

    fn load_state_for_test() -> (AppState, LoadedImage) {
        let temp = sample_dataset();
        let settings = YoDaSettings {
            image_base_path: temp.path().join("images"),
            label_base_path: temp.path().join("labels"),
            class_info: None,
            color_map: None,
            host: None,
            port: 8080,
            review_csv: None,
            sidecars: false,
            reviewer: None,
        };
        let repository = LocalDatasetRepository::new(settings);
        let services = RepositoryBackedAppServices::new(repository);
        let loaded = services
            .load_image(&temp.path().join("images/train/test1.jpg"))
            .expect("load image");
        (AppState::default(), loaded)
    }

    #[test]
    fn defaults_to_locked_viewer_state() {
        let state = AppState::default();
        assert_eq!(state.access_mode, AccessMode::Locked);
        assert_eq!(state.interaction_mode, InteractionMode::Edit);
        assert!(state.show_segmask);
        assert!(!state.show_bbox);
        assert_eq!(state.status.object_count, 0);
    }

    #[test]
    fn image_load_preserves_lock_state_across_images() {
        let temp = sample_dataset();
        let settings = YoDaSettings {
            image_base_path: temp.path().join("images"),
            label_base_path: temp.path().join("labels"),
            class_info: None,
            color_map: None,
            host: None,
            port: 8080,
            review_csv: None,
            sidecars: false,
            reviewer: None,
        };
        let services =
            RepositoryBackedAppServices::new(LocalDatasetRepository::new(settings));
        let mut state =
            AppState { access_mode: AccessMode::Unlocked, ..AppState::default() };

        let first = services
            .load_image(&temp.path().join("images/train/test1.jpg"))
            .expect("load first image");
        apply_action(&mut state, AppAction::ImageLoaded(first))
            .expect("apply first load");
        let second = services
            .load_image(&temp.path().join("images/train/test2.png"))
            .expect("load second image");
        apply_action(&mut state, AppAction::ImageLoaded(second))
            .expect("apply second load");

        assert_eq!(state.access_mode, AccessMode::Unlocked);
        assert_eq!(state.selected_object_index, None);
        assert_eq!(state.current_labels.len(), 1);
    }

    #[test]
    fn locked_state_blocks_edit_actions() {
        let (mut state, loaded) = load_state_for_test();
        apply_action(&mut state, AppAction::ImageLoaded(loaded)).expect("load state");
        state.selected_object_index = Some(0);
        state.interaction_mode = InteractionMode::Draw;
        state.drawing_vertices = vec![
            Point::new(10.0, 10.0),
            Point::new(20.0, 10.0),
            Point::new(20.0, 20.0),
        ];

        let draw_mode = apply_action(
            &mut state,
            AppAction::SetInteractionMode(InteractionMode::Draw),
        )
        .expect("apply draw mode");
        assert_eq!(draw_mode.blocked, Some(EditOperation::EnterDrawMode));

        let delete =
            apply_action(&mut state, AppAction::DeleteSelectedLabel).expect("delete");
        assert_eq!(delete.blocked, Some(EditOperation::DeleteLabel));

        let change = apply_action(
            &mut state,
            AppAction::ChangeLabelClass { label_index: 0, class_id: 9 },
        )
        .expect("change class");
        assert_eq!(change.blocked, Some(EditOperation::ChangeLabelClass));

        let finish =
            apply_action(&mut state, AppAction::FinishDrawing).expect("finish drawing");
        assert_eq!(finish.blocked, Some(EditOperation::FinishDrawing));
    }

    #[test]
    fn class_and_object_visibility_both_apply() {
        let (mut state, loaded) = load_state_for_test();
        apply_action(&mut state, AppAction::ImageLoaded(loaded)).expect("load state");

        apply_action(
            &mut state,
            AppAction::SetObjectVisibility { label_index: 0, visible: false },
        )
        .expect("set object visibility");
        apply_action(
            &mut state,
            AppAction::SetClassVisibility { class_id: 2, visible: false },
        )
        .expect("set class visibility");

        let visible = state.visible_labels();
        assert!(!visible[0].visible);
        assert!(!visible[1].visible);
    }

    #[test]
    fn show_and_hide_all_classes() {
        let (mut state, loaded) = load_state_for_test();
        apply_action(&mut state, AppAction::ImageLoaded(loaded)).expect("load state");
        state.class_map =
            std::collections::HashMap::from([(7, String::from("unused"))]);
        state.class_index =
            std::collections::HashMap::from([(String::from("other.jpg"), vec![9])]);

        apply_action(&mut state, AppAction::SetAllClassesVisibility(false))
            .expect("hide all");
        assert!(state.visible_labels().iter().all(|label| !label.visible));
        for class_id in [7, 9] {
            assert!(state.hidden_classes.contains(&class_id), "class {class_id}");
        }

        apply_action(&mut state, AppAction::SetAllClassesVisibility(true))
            .expect("show all");
        assert!(state.hidden_classes.is_empty());
        assert!(state.visible_labels().iter().all(|label| label.visible));
    }

    #[test]
    fn delete_clears_invalid_selection() {
        let (mut state, loaded) = load_state_for_test();
        state.access_mode = AccessMode::Unlocked;
        apply_action(&mut state, AppAction::ImageLoaded(loaded)).expect("load state");
        state.selected_object_index = Some(1);

        let result =
            apply_action(&mut state, AppAction::DeleteLabel { label_index: 1 })
                .expect("delete label");
        assert_eq!(state.selected_object_index, None);
        assert_eq!(state.current_labels.len(), 1);
        assert!(matches!(result.effects[0], AppEffect::PersistLabels { .. }));
    }

    #[test]
    fn drawing_lifecycle_appends_label_and_requests_save() {
        let (mut state, loaded) = load_state_for_test();
        state.access_mode = AccessMode::Unlocked;
        apply_action(&mut state, AppAction::ImageLoaded(loaded)).expect("load state");
        apply_action(&mut state, AppAction::SetDrawClassId(7)).expect("set draw class");
        apply_action(&mut state, AppAction::SetInteractionMode(InteractionMode::Draw))
            .expect("set draw mode");
        apply_action(&mut state, AppAction::AddDrawingVertex(Point::new(10.0, 10.0)))
            .expect("add vertex 1");
        apply_action(&mut state, AppAction::AddDrawingVertex(Point::new(20.0, 10.0)))
            .expect("add vertex 2");
        apply_action(&mut state, AppAction::AddDrawingVertex(Point::new(20.0, 20.0)))
            .expect("add vertex 3");

        let result =
            apply_action(&mut state, AppAction::FinishDrawing).expect("finish drawing");
        assert_eq!(state.current_labels.len(), 3);
        assert_eq!(state.current_labels[2].class_id, 7);
        assert!(state.drawing_vertices.is_empty());
        assert_eq!(state.interaction_mode, InteractionMode::Edit);
        assert!(matches!(result.effects[0], AppEffect::PersistLabels { .. }));
    }

    #[test]
    fn service_loads_repository_backed_image_state() {
        let temp = sample_dataset();
        let settings = YoDaSettings {
            image_base_path: temp.path().join("images"),
            label_base_path: temp.path().join("labels"),
            class_info: None,
            color_map: None,
            host: None,
            port: 8080,
            review_csv: None,
            sidecars: false,
            reviewer: None,
        };
        let services =
            RepositoryBackedAppServices::new(LocalDatasetRepository::new(settings));

        let loaded = services
            .load_image(Path::new(&temp.path().join("images/train/test2.png")))
            .expect("load image");
        assert_eq!(
            loaded.image_dimensions,
            ImageDimensions { width: 640, height: 480 }
        );
        assert_eq!(loaded.labels.len(), 1);
        assert!(loaded.label_path.ends_with("test2.txt"));
    }

    #[test]
    fn service_persists_labels_through_repository() {
        let temp = sample_dataset();
        let settings = YoDaSettings {
            image_base_path: temp.path().join("images"),
            label_base_path: temp.path().join("labels"),
            class_info: None,
            color_map: None,
            host: None,
            port: 8080,
            review_csv: None,
            sidecars: false,
            reviewer: None,
        };
        let services =
            RepositoryBackedAppServices::new(LocalDatasetRepository::new(settings));
        let mut loaded = services
            .load_image(Path::new(&temp.path().join("images/train/test2.png")))
            .expect("load image");
        loaded.labels[0].class_id = 8;

        services
            .persist_labels(&loaded.image_path, &loaded.labels)
            .expect("persist labels");

        let written = fs::read_to_string(temp.path().join("labels/train/test2.txt"))
            .expect("read labels");
        assert!(written.starts_with("8 "));
    }

    /// test1.jpg (640 x 480), editing unlocked. Label 0: polygon with box
    /// [0.05, 0.2, 0.3, 0.8]; label 1: square (320,240)-(448,432).
    fn unlocked_state() -> AppState {
        let (mut state, loaded) = load_state_for_test();
        state.access_mode = AccessMode::Unlocked;
        apply_action(&mut state, AppAction::ImageLoaded(loaded)).expect("load state");
        state
    }

    fn act(state: &mut AppState, action: AppAction) -> ActionResult {
        apply_action(state, action).expect("apply action")
    }

    fn saved_edit(result: &ActionResult) -> Option<LabelEdit> {
        result.effects.first().map(|AppEffect::PersistLabels { edit, .. }| *edit)
    }

    fn hint(bbox: [f32; 4], bucket: &str) -> InstanceHint {
        InstanceHint {
            bbox,
            bucket: bucket.into(),
            p_correct: Some(0.5),
            reasons: Vec::new(),
            alt_class: None,
        }
    }

    /// Bucket of each label's hint, `-` for none.
    fn buckets(state: &AppState) -> String {
        state
            .label_hints()
            .iter()
            .map(|hint| hint.map_or("-", |hint| hint.bucket.as_str()))
            .collect::<Vec<_>>()
            .join(",")
    }

    #[test]
    fn vertices_move_insert_and_delete() {
        let mut state = unlocked_state();
        let moved = act(
            &mut state,
            AppAction::MoveVertex {
                label_index: 1,
                vertex: 0,
                point: Point::new(300.0, 200.0),
            },
        );
        assert_eq!(saved_edit(&moved), Some(LabelEdit::GeometryChanged));
        let label = &state.current_labels[1];
        assert_eq!(label.pixel_points[0], Point::new(300.0, 200.0));
        assert_eq!(&label.normalized_coords[..2], &[300.0 / 640.0, 200.0 / 480.0]);
        assert_eq!(label.pixel_bbox, PixelBBox::new(300.0, 200.0, 148.0, 232.0));

        act(
            &mut state,
            AppAction::InsertVertex {
                label_index: 1,
                at: 1,
                point: Point::new(380.0, 230.0),
            },
        );
        assert_eq!(state.current_labels[1].pixel_points.len(), 5);
        assert_eq!(state.current_labels[1].pixel_points[1], Point::new(380.0, 230.0));
        assert_eq!(state.selected_vertex, Some(1));

        let deleted =
            act(&mut state, AppAction::DeleteVertex { label_index: 1, vertex: 1 });
        assert_eq!(saved_edit(&deleted), Some(LabelEdit::GeometryChanged));
        assert_eq!(state.current_labels[1].pixel_points.len(), 4);
        assert_eq!(state.selected_vertex, None);
    }

    #[test]
    fn vertices_are_clamped_to_the_image() {
        let mut state = unlocked_state();
        act(
            &mut state,
            AppAction::MoveVertex {
                label_index: 1,
                vertex: 2,
                point: Point::new(-50.0, 900.0),
            },
        );
        assert_eq!(state.current_labels[1].pixel_points[2], Point::new(0.0, 480.0));
        act(
            &mut state,
            AppAction::InsertVertex {
                label_index: 1,
                at: 0,
                point: Point::new(700.0, -1.0),
            },
        );
        assert_eq!(state.current_labels[1].pixel_points[0], Point::new(640.0, 0.0));
    }

    #[test]
    fn polygons_keep_at_least_three_vertices() {
        let mut state = unlocked_state();
        act(&mut state, AppAction::DeleteVertex { label_index: 1, vertex: 0 });
        assert_eq!(state.current_labels[1].pixel_points.len(), 3);
        let refused =
            act(&mut state, AppAction::DeleteVertex { label_index: 1, vertex: 0 });
        assert!(refused.effects.is_empty());
        assert_eq!(state.current_labels[1].pixel_points.len(), 3);
        assert!(state.status.error_text.is_some());
    }

    #[test]
    fn delete_key_removes_the_selected_vertex_before_the_object() {
        let mut state = unlocked_state();
        act(&mut state, AppAction::SelectLabel { label_index: Some(1) });
        act(&mut state, AppAction::SelectVertex(Some(0)));
        act(&mut state, AppAction::DeleteSelectedLabel);
        assert_eq!(state.current_labels.len(), 2);
        assert_eq!(state.current_labels[1].pixel_points.len(), 3);
        assert_eq!(state.selected_vertex, None);

        act(&mut state, AppAction::DeleteSelectedLabel);
        assert_eq!(state.current_labels.len(), 1);
    }

    #[test]
    fn vertex_edits_need_unlocked_editing() {
        let mut state = unlocked_state();
        state.access_mode = AccessMode::Locked;
        let result = act(
            &mut state,
            AppAction::MoveVertex {
                label_index: 1,
                vertex: 0,
                point: Point::new(1.0, 1.0),
            },
        );
        assert_eq!(result.blocked, Some(EditOperation::EditVertex));
        let undo = act(&mut state, AppAction::Undo);
        assert_eq!(undo.blocked, Some(EditOperation::Undo));
    }

    #[test]
    fn undo_reverts_each_kind_of_edit() {
        let mut state = unlocked_state();
        let original = state.current_labels.clone();
        let edits = [
            AppAction::ChangeLabelClass { label_index: 0, class_id: 9 },
            AppAction::DeleteLabel { label_index: 0 },
            AppAction::MoveVertex {
                label_index: 0,
                vertex: 0,
                point: Point::new(1.0, 1.0),
            },
            AppAction::InsertVertex {
                label_index: 0,
                at: 0,
                point: Point::new(2.0, 2.0),
            },
            AppAction::DeleteVertex { label_index: 0, vertex: 0 },
        ];
        for action in edits {
            let before = state.current_labels.clone();
            act(&mut state, action);
            assert_ne!(state.current_labels, before);
            let undone = act(&mut state, AppAction::Undo);
            assert_eq!(saved_edit(&undone), Some(LabelEdit::Undone));
            assert_eq!(state.current_labels, before);
        }

        act(&mut state, AppAction::SetInteractionMode(InteractionMode::Draw));
        for (x, y) in [(10.0, 10.0), (20.0, 10.0), (20.0, 20.0)] {
            act(&mut state, AppAction::AddDrawingVertex(Point::new(x, y)));
        }
        act(&mut state, AppAction::FinishDrawing);
        assert_eq!(state.current_labels.len(), 3);
        act(&mut state, AppAction::Undo);
        assert_eq!(state.current_labels, original);

        // Nothing left to undo.
        assert!(act(&mut state, AppAction::Undo).effects.is_empty());
    }

    #[test]
    fn undo_walks_back_at_least_twenty_steps() {
        let mut state = unlocked_state();
        let original = state.current_labels.clone();
        for class_id in 0..25 {
            act(&mut state, AppAction::ChangeLabelClass { label_index: 1, class_id });
        }
        for _ in 0..25 {
            act(&mut state, AppAction::Undo);
        }
        assert_eq!(state.current_labels, original);
    }

    #[test]
    fn undo_history_is_dropped_when_another_image_opens() {
        let mut state = unlocked_state();
        act(&mut state, AppAction::DeleteLabel { label_index: 0 });
        assert_eq!(state.undo_stack.len(), 1);
        let (_, other) = load_state_for_test();
        act(&mut state, AppAction::ImageLoaded(other));
        assert!(state.undo_stack.is_empty());
        assert!(act(&mut state, AppAction::Undo).effects.is_empty());
    }

    #[test]
    fn hints_stay_on_untouched_instances() {
        let mut state = unlocked_state();
        state.hints = vec![
            hint([0.05, 0.2, 0.3, 0.8], "red"),
            hint([0.5, 0.5, 0.7, 0.9], "yellow"),
            // Same box as the previous hint: the first match wins.
            hint([0.5, 0.5, 0.7, 0.9], "green"),
        ];
        assert_eq!(buckets(&state), "red,yellow");

        act(&mut state, AppAction::ChangeLabelClass { label_index: 1, class_id: 7 });
        assert_eq!(buckets(&state), "red,yellow", "class change keeps the hint");

        act(&mut state, AppAction::DeleteLabel { label_index: 0 });
        assert_eq!(buckets(&state), "yellow", "deleting a neighbor keeps the hint");

        act(
            &mut state,
            AppAction::MoveVertex {
                label_index: 0,
                vertex: 0,
                point: Point::new(300.0, 240.0),
            },
        );
        assert_eq!(buckets(&state), "-", "moved vertex: no match");
    }

    #[test]
    fn hints_match_bbox_labels_by_their_corners() {
        let label = LabelObject {
            index: 0,
            class_id: 1,
            label_type: LabelType::Bbox,
            normalized_coords: vec![0.5, 0.5, 0.4, 0.6],
            pixel_points: Vec::new(),
            pixel_bbox: PixelBBox::new(0.0, 0.0, 1.0, 1.0),
            visible: true,
        };
        let hints = [hint([0.3, 0.2, 0.70005, 0.8], "red")];
        assert!(match_hints(&[label], &hints)[0].is_some());
    }

    #[test]
    fn g_cycles_red_then_yellow_instances() {
        let mut state = unlocked_state();
        state.hints = vec![
            hint([0.05, 0.2, 0.3, 0.8], "yellow"),
            hint([0.5, 0.5, 0.7, 0.9], "red"),
        ];
        let mut select = |forward| {
            act(&mut state, AppAction::SelectFlagged { forward });
            state.selected_object_index
        };
        assert_eq!(select(true), Some(1));
        assert_eq!(select(true), Some(0));
        assert_eq!(select(true), Some(1));
        assert_eq!(select(false), Some(0));
    }

    #[test]
    fn status_filter_and_progress_on_a_mixed_set() {
        let paths = ["todo.jpg", "done.jpg", "auto.jpg", "none.jpg"];
        let mut state = AppState::default();
        assert_eq!(state.review_progress(), None, "sidecars off");
        act(
            &mut state,
            AppAction::ReviewStatusesLoaded(Some(HashMap::from([
                (String::from("todo.jpg"), String::from("todo")),
                (String::from("done.jpg"), String::from("done")),
                (String::from("auto.jpg"), String::from("auto")),
            ]))),
        );
        assert_eq!(state.review_progress(), Some((1, 2)));

        let shown = |state: &AppState| {
            paths
                .into_iter()
                .filter(|path| state.image_matches_filter(path))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&state), paths);
        act(&mut state, AppAction::SetStatusFilter(StatusFilter::Todo));
        assert!(state.filter_active());
        assert_eq!(shown(&state), ["todo.jpg"]);
        act(&mut state, AppAction::SetStatusFilter(StatusFilter::Done));
        assert_eq!(shown(&state), ["done.jpg"]);

        act(
            &mut state,
            AppAction::ReviewStatusChanged {
                image_path: String::from("todo.jpg"),
                status: String::from("done"),
            },
        );
        assert_eq!(shown(&state), ["todo.jpg", "done.jpg"]);
        assert_eq!(state.review_progress(), Some((2, 2)));
    }
}
