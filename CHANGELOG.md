# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
