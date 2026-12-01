# YoDa Viewer
YOLO Dataset viewer — review and edit Ultralytics YOLO segmentation & bounding-box labels in your browser.

## Build & Run

### Requirements
- Rust 1.89+ via [rustup](https://rustup.rs); `rust-toolchain.toml` selects the stable toolchain
- `dx` CLI (Dioxus), same version as `dioxus` in `Cargo.toml`
- System packages, on Ubuntu / Debian:

```bash
# Server, web bundle and tests
sudo apt install build-essential pkg-config libssl-dev
rustup target add wasm32-unknown-unknown
cargo install dioxus-cli --version 0.7.10 --locked

# Desktop app; `cargo test --workspace` builds it too
sudo apt install libwebkit2gtk-4.1-dev libxdo-dev libayatana-appindicator3-dev
```

Without the desktop packages, run the tests with `cargo test --workspace --exclude yoda-desktop`.

On Ubuntu/Debian, `libwebkit2gtk-4.1-dev` pulls in the GTK 3, libsoup 3 and JavaScriptCoreGTK 4.1 development files. On other distributions, install their equivalents: GTK 3, WebKitGTK 4.1, libsoup 3, JavaScriptCoreGTK 4.1 and `libxdo`. The build reports the exact `pkg-config` name of anything missing.

### Build

```bash
# Web server (Axum + Dioxus fullstack)
cargo build -p yoda-web --features server --release

# Desktop app
cargo build -p yoda-desktop --release

# Whole workspace (needs the desktop packages above on Linux)
cargo build --workspace
```

Release binaries are written to `target/release/`.

### Web App
```bash
cargo run -p yoda-web --features server
```
The server starts on port **8080** by default. If that port is in use it automatically increments until a free port is found.

### Desktop App
```bash
cargo run -p yoda-desktop
```

### Configuration
All settings are read from environment variables (or a `.env` file):

| Variable | Description | Default |
|---|---|---|
| `YODA_IMAGE_BASE_PATH` | Root folder that contains the images | (required) |
| `YODA_LABEL_BASE_PATH` | Root folder that contains the YOLO `.txt` label files (must mirror the image folder structure) | (required) |
| `YODA_CLASS_INFO_YAML` | Path to dataset YAML with class names (Ultralytics format, `names:` key) | — |
| `YODA_COLOR_MAP_YAML` | Path to a color-map YAML (`class_id: "#RRGGBB"`) | — |
| `YODA_HOST` | Host for the web server | `127.0.0.1` |
| `YODA_PORT` | Port for the web server | `8080` |
| `YODA_REVIEW_CSV` | Review CSV: only show the images it lists (see [Review list](#review-list-csv)). Same as `--review-csv` | — |
| `YODA_SIDECARS` | `1` or `true`: read and write a `.meta.json` sidecar next to every label file (see [Review with sidecars](#review-with-sidecars)) | off |
| `YODA_REVIEWER` | Name written as `user` into every sidecar changelog entry YoDa adds | — |

### Docker
Run the container as your own user, so that the label files it writes belong to you, with the image root mounted read-only:

```bash
docker build -t yoda-viewer .
docker run --rm -p 8080:8080 --user "$(id -u):$(id -g)" \
  -v /path/to/images:/data/images:ro \
  -v /path/to/labels:/data/labels \
  yoda-viewer
```

The user needs no account in the image. YoDa only writes below the label root: label files, sidecars, and its caches (`.yoda_index.sqlite`, `.yoda_thumbs/`), so that folder must be writable for that user.

## Features

### Viewing
- **File tree** on the left shows the image folder hierarchy; click any image to open it.
- **Next / previous image**: <kbd>↓</kbd> / <kbd>↑</kbd> or <kbd>S</kbd> / <kbd>W</kbd>, in tree order. Collapsed folders open as needed, and images hidden by the class filter are skipped.
- **Segmentation masks** and/or **bounding boxes** are drawn as SVG overlays on top of the image.
- Toggle overlays with the **Show Bounding Boxes** / **Show Segmentation** checkboxes.
- Toggle **Class ID** and **Class Name** display on each object.
- **Zoom & pan**: mouse-wheel zoom, click-and-drag pan, plus toolbar buttons for *Fit to screen*, *Zoom in*, *Zoom out*, and *100 %*.
- **Lock view** (top-right corner of the image): keeps zoom and position when switching images, e.g. to compare the same spot in two frames. Zooming and panning still work; double-click resets the view.

### Right drawer — Class legend
- Every class present in the current image is listed with its colour and name.
- Each class has a **checkbox** — uncheck it to hide *all* objects of that class at once.
- **Show all** / **Hide all** next to the heading toggle every class at once (also for images opened afterwards).

### Right drawer — Object list
- Each detected object is shown with:
  - An **eye icon** (👁) to toggle visibility of that single object.
  - A **class dropdown** to reassign the object to a different class. Changes are **saved to disk** immediately.
  - A **type badge** (`[poly]` for segmentation, `[bbox]` for bounding box).

### Review list (CSV)
Review a specific set of images (e.g. the output of a label QA script) instead of the whole dataset. Either click **Load review CSV...** at the top of the dataset panel and pick the file (**Reset** goes back to the full dataset), or start the server with it:

```bash
cargo run -p yoda-web --features server -- --review-csv issues.csv
# or: YODA_REVIEW_CSV=issues.csv cargo run -p yoda-web --features server
```

```csv
image_path,label_path,issue
images/A66/seq_01/seq_01_000122.jpg,labels/A66/seq_01/seq_01_000122.txt,"[high] gpu_static_arm: degenerate polygon (fill 0.001, area 42 px2)"
```

- `image_path` (required) is relative to `YODA_IMAGE_BASE_PATH`, `label_path` (optional, must be a `.txt` file) to `YODA_LABEL_BASE_PATH`. A leading folder matching the root's own name is accepted too, so `images/A66/...` works with `YODA_IMAGE_BASE_PATH=/data/images`. Without `label_path`, the usual mirrored label path is used.
- `issue` (optional) is shown above the image and as a tooltip in the tree. An image listed on several rows shows all of its issues.
- The tree contains only the listed images (folders expanded). The class filter, editing and saving work as usual; labels are written to the CSV's `label_path`.
- The tree opens on the first listed image. Rows whose image cannot be found are skipped; the panel shows how many (hover for details) and the server log lists them. A CSV in which no row resolves is rejected (at startup: the server does not start).
- An uploaded list is kept in memory only, until **Reset**, another upload or a server restart.

### Editing
- **Change class**: select a new class from the dropdown next to any object — the label file is updated on disk automatically.
- **Hide / show by class**: use the class-legend checkboxes.
- **Hide / show individual objects**: use the eye-icon buttons in the object list.
- **Edit polygon vertices** (Edit mode, editing unlocked): the selected polygon shows a handle on every vertex. Drag a handle to move the vertex (kept inside the image), click an edge to insert a vertex there, and select a handle and press <kbd>Delete</kbd> / <kbd>Backspace</kbd> to remove it (a polygon keeps at least 3). Without a selected vertex, <kbd>Delete</kbd> removes the object. Handles keep their size at every zoom level; each completed drag is saved once.
- **Undo**: <kbd>Ctrl</kbd>+<kbd>Z</kbd> (<kbd>Cmd</kbd>+<kbd>Z</kbd> on macOS) or **Undo** reverts the last label edit on the open image (class change, delete, new polygon, vertex move/insert/delete), up to 50 steps. The history is dropped when another image is opened. An undo is saved like any edit.
- **Safe writes**: label files are written to a temporary file and renamed over the original. A label file that does not parse is reported for its image and never overwritten.

### Review with sidecars
With `YODA_SIDECARS=1`, every label file `frame.txt` has a sidecar `frame.meta.json` next to it (also for labels given by `label_path` in a review CSV). It records where the label came from, its review state, a changelog, and review hints from an external pipeline (schema version 1):

```json
{
  "schema_version": 1,
  "image": "P17/TA_0712/frame_000123.jpg",
  "source": {"type": "autolabel", "run_id": "2026-12-05_P17_r1"},
  "review": {"status": "todo", "reviewed_at": null, "seconds_spent": null},
  "changelog": [{"at": "2026-12-05T02:14:03Z", "actor": "autolabel", "action": "created", "label_sha256": "9f2c…"}],
  "autolabel": {"instances": [{"bbox": [0.412, 0.53, 0.53, 0.624], "bucket": "yellow", "p_correct": 0.83, "reasons": ["cls_margin_low"], "alt_class": "uld_highloader"}]}
}
```

- **What YoDa writes**: only the `review` block and the `changelog`; every other key is written back unchanged, atomically. Each label save updates one `edited` entry per image visit (`ops` counts `added`, `deleted`, `class_changed`, `geometry_changed`, `undone`), and *Mark reviewed* appends a `reviewed` entry. A missing sidecar is created on the first save (`source.type` is `manual` for a new label file, `unknown` otherwise). A sidecar YoDa cannot read (invalid JSON, `schema_version` above 1) is left alone with a warning; the label is still saved.
- **Mark reviewed & next**: <kbd>Ctrl</kbd>+<kbd>Enter</kbd> (<kbd>Cmd</kbd>+<kbd>Enter</kbd>) or the toolbar button sets `review.status` to `done` with the time spent and opens the next image, honoring the filters.
- **Review status**: reviewed images carry a ✓ in the tree. The status filter (*All*, *To do*, *Done*) above the class filter hides images in the tree and for keyboard navigation; images with another status or without a sidecar appear only under *All*. Next to it, the progress reads `done / (to do + done)` for the current image set.
- **Review hints**: an object whose box matches an `autolabel.instances[].bbox` gets that hint. Red and yellow objects are marked with a dashed box and a badge (`!` red, `?` yellow), and the object list shows bucket, `p_correct`, reasons and `alt_class`. **Hints** in the toolbar toggles them. <kbd>G</kbd> / <kbd>Shift</kbd>+<kbd>G</kbd> select the next / previous flagged object (red first, then yellow), <kbd>C</kbd> opens the class dropdown of the selected object, so typing picks the class.
- Without `YODA_SIDECARS`, YoDa reads and writes no sidecar and shows none of this.

Remote data over sshfs (Azure Arc SSH): see section 13.2 of the user guide.

See [docs/user-guide.md](docs/user-guide.md) for the full user guide (search, filtering, index database).

## Workspace

- **crates/yoda-core**: labels, geometry, and shared domain types
- **crates/yoda-config**: dataset YAML and runtime configuration
- **crates/yoda-data**: filesystem-backed repository layer and dataset tree indexing
- **crates/yoda-app**: app state and action orchestration
- **crates/yoda-ui**: shared Dioxus components
- **crates/yoda-web**: Axum plus Dioxus fullstack entrypoint
- **crates/yoda-desktop**: Dioxus desktop entrypoint

## Development

```bash
# Format
cargo fmt --all

# Lint
cargo clippy --workspace --all-targets --all-features -- -D warnings

# Test
cargo test --workspace

# Serve web app (requires dx CLI)
pwsh ./scripts/rust-dev.ps1 serve-web
dx serve --package yoda-web --platform web

# Serve desktop app (requires dx CLI)
pwsh ./scripts/rust-dev.ps1 serve-desktop
dx serve --package yoda-desktop --platform desktop
```

Install the Dioxus CLI if not already present (see [Requirements](#requirements)):
```bash
cargo install dioxus-cli --version 0.7.10 --locked
```

## Example Usage

Set the required dataset environment variables and run:

**Web app:**
```bash
export YODA_IMAGE_BASE_PATH="example_data/images"
export YODA_LABEL_BASE_PATH="labels"
export YODA_CLASS_INFO_YAML="example_data/carparts-seg.yaml"
export YODA_COLOR_MAP_YAML="example/color_map.yaml"
cargo run -p yoda-web --features server
```

**Desktop app:**
```bash
export YODA_IMAGE_BASE_PATH="example_data/images"
export YODA_LABEL_BASE_PATH="labels"
export YODA_CLASS_INFO_YAML="example_data/carparts-seg.yaml"
export YODA_COLOR_MAP_YAML="example/color_map.yaml"
cargo run -p yoda-desktop
```

On Windows (PowerShell):
```powershell
$env:YODA_IMAGE_BASE_PATH = "example_data/images"
$env:YODA_LABEL_BASE_PATH = "labels"
$env:YODA_CLASS_INFO_YAML = "example_data/carparts-seg.yaml"
$env:YODA_COLOR_MAP_YAML = "example/color_map.yaml"
cargo run -p yoda-web --features server
# or
cargo run -p yoda-desktop
```
