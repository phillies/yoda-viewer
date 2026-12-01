# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0] - 2026-11-30

### Added

- add `.meta.json` label sidecars behind `YODA_SIDECARS`: every label save updates a per-visit `edited` changelog entry, missing sidecars are created, and unknown keys are preserved; `YODA_REVIEWER` adds the reviewer name to each entry
- add review state: "Mark reviewed & next" (`Ctrl+Enter` / `Cmd+Enter`), a ✓ marker in the tree, an All / To do / Done status filter that keyboard navigation honors, and a progress counter (`GET /api/review-status`, `POST /api/review-status/done`)
- add per-instance review hints from `autolabel.instances`: dashed boxes with badges for red and yellow instances, hint details in the object list, a Hints toggle, `G` / `Shift+G` to jump between flagged instances and `C` to open the class dropdown
- add polygon vertex editing: drag handles to move vertices, click an edge to insert one, `Delete` / `Backspace` removes the selected vertex; handles keep their on-screen size at every zoom level
- add undo (`Ctrl+Z` / `Cmd+Z` and an Undo button) for up to 50 label edits per image visit
- document running the Docker image as a non-root user with `docker run --user`

### Changed

- write label files atomically (temporary file, then rename)
- report label files that do not parse (HTTP 422) and refuse to overwrite them, instead of showing them as empty
- build the SQLite class-index cache for the server only, so the browser bundle no longer contains SQLite (which made the Docker web build fail to link)
- pin `dioxus-cli` to 0.7.10 in the Dockerfile, matching the locked `dioxus` version
- make the plain server image the default Docker build target again; since the sshfs variant was added it had become the default

## [0.3.0] - 2026-11-27

### Added

- add review CSV mode via `--review-csv <path>` or `YODA_REVIEW_CSV` to scope the file tree, class index, and issue banners to listed images
- add runtime review CSV endpoints (`GET /api/review`, `PUT /api/review`, `DELETE /api/review`) with UI and fallback page upload/reset controls and skipped-row warning summaries
- add keyboard image navigation (`ArrowDown`/`ArrowUp` and `S`/`W`) in tree order, automatically expanding folders and skipping class-filtered images
- add view lock toggle to preserve zoom and pan position when switching images
- add show-all and hide-all controls in the class legend to toggle visibility for all classes at once
- add `yoda-viewer` binary crate for running the web server directly

### Changed

- reduce SVG overlay class label tag size to half its previous scale
- require Rust 1.89 or newer (MSRV)
- cross-compile the Docker server image on the native build platform with a configurable `DEPLOY_PLATFORM` build argument
