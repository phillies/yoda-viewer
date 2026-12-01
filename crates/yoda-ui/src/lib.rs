use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use dioxus::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use yoda_app::{
    AccessMode, AppAction, AppEffect, AppState, InteractionMode, LoadedImage,
    StatusFilter, apply_action,
};
use yoda_core::{
    LabelObject, LabelType, PixelBBox, Point, RenderOptions, render_labels_to_svg,
};
use yoda_data::{
    DatasetStats, FilterMode, FlatNode, InstanceHint, LabelEdit, NodeIcon, NodeKind,
    SidecarSummary,
};

pub const PAN_ZOOM_SCRIPT: &str = r#"
(function () {
    if (window.__yodaPanZoomController) {
        return;
    }

    const controller = {
        container: null,
        stage: null,
        zoom: 1,
        panX: 0,
        panY: 0,
        dragging: false,
        lastX: 0,
        lastY: 0,
        imageKey: "",
        containerObserver: null,
        documentObserver: null,
        cleanup: null,
    };
    window.__yodaPanZoomController = controller;

    function clamp(value, min, max) {
        return Math.min(max, Math.max(min, value));
    }

    function updateStage() {
        if (!controller.container || !document.contains(controller.container)) {
            controller.stage = null;
            return false;
        }

        controller.stage = controller.container.querySelector('[data-panzoom-stage="true"]');
        if (!controller.stage) {
            controller.container.style.cursor = 'default';
            return false;
        }

        const nextKey = controller.stage.getAttribute('data-image-key') || '';
        if (nextKey !== controller.imageKey) {
            controller.imageKey = nextKey;
            // "Lock view" keeps zoom and position when switching images.
            if (controller.container.dataset.viewLock !== 'true') {
                controller.zoom = 1;
                controller.panX = 0;
                controller.panY = 0;
            }
        }

        return true;
    }

    function applyTransform() {
        if (!controller.stage && !updateStage()) {
            return;
        }

        controller.stage.style.transform = `translate(${controller.panX}px, ${controller.panY}px) scale(${controller.zoom})`;
        controller.container.dataset.zoom = controller.zoom.toFixed(2);
        // Image pixels per screen pixel: sizes vertex handles and hint marks
        // in the SVG overlays so they look the same at every zoom level.
        const image = controller.stage.querySelector('img.main-image');
        const shown = image ? image.getBoundingClientRect().width : 0;
        if (image && image.naturalWidth && shown) {
            controller.container.style.setProperty('--yoda-unit', String(image.naturalWidth / shown));
        }
        controller.container.style.cursor = controller.dragging ? 'grabbing' : 'grab';
    }

    function stopDragging() {
        controller.dragging = false;
        if (controller.container) {
            controller.container.style.cursor = controller.stage ? 'grab' : 'default';
        }
    }

    function resetView() {
        controller.zoom = 1;
        controller.panX = 0;
        controller.panY = 0;
        applyTransform();
    }

    function handleContainerMutations() {
        updateStage();
        applyTransform();
    }

    function bindContainer(container) {
        if (controller.container === container) {
            handleContainerMutations();
            return;
        }

        if (controller.cleanup) {
            controller.cleanup();
            controller.cleanup = null;
        }

        controller.container = container;
        controller.stage = null;
        controller.imageKey = '';
        stopDragging();

        const onWheel = function (event) {
            if (!updateStage()) {
                return;
            }

            event.preventDefault();
            const rect = controller.container.getBoundingClientRect();
            const pointerX = event.clientX - rect.left;
            const pointerY = event.clientY - rect.top;
            const nextZoom = clamp(controller.zoom * (event.deltaY < 0 ? 1.1 : 0.9), 0.25, 6.0);
            const ratio = nextZoom / controller.zoom;

            controller.panX = pointerX - (pointerX - controller.panX) * ratio;
            controller.panY = pointerY - (pointerY - controller.panY) * ratio;
            controller.zoom = nextZoom;
            applyTransform();
        };

        const onMouseDown = function (event) {
            if (event.button !== 0 || !updateStage()) {
                return;
            }
            // Skip drag in polygon-draw mode – clicks are handled by the SVG draw overlay.
            if (controller.container && controller.container.dataset.drawMode === 'true') {
                return;
            }
            // Vertex handles and polygon edges handle their own drags and clicks.
            if (event.target.closest && event.target.closest('[data-no-pan]')) {
                return;
            }

            controller.dragging = true;
            controller.lastX = event.clientX;
            controller.lastY = event.clientY;
            applyTransform();
            event.preventDefault();
        };

        const onMouseMove = function (event) {
            if (!controller.dragging || !controller.stage) {
                return;
            }

            controller.panX += event.clientX - controller.lastX;
            controller.panY += event.clientY - controller.lastY;
            controller.lastX = event.clientX;
            controller.lastY = event.clientY;
            applyTransform();
        };

        const onDoubleClick = function () {
            // In edit mode, double-click is reserved for label selection — skip view reset.
            if (controller.container && controller.container.dataset.editMode === 'unlocked') {
                return;
            }
            if (!updateStage()) {
                return;
            }

            resetView();
        };

        controller.container.addEventListener('wheel', onWheel, { passive: false });
        controller.container.addEventListener('mousedown', onMouseDown);
        controller.container.addEventListener('dblclick', onDoubleClick);
        // `load` does not bubble: listen in the capture phase for the image.
        controller.container.addEventListener('load', handleContainerMutations, true);
        window.addEventListener('resize', handleContainerMutations);
        window.addEventListener('mousemove', onMouseMove);
        window.addEventListener('mouseup', stopDragging);
        window.addEventListener('mouseleave', stopDragging);

        controller.containerObserver = new MutationObserver(handleContainerMutations);
        controller.containerObserver.observe(controller.container, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-image-key'] });

        controller.cleanup = function () {
            stopDragging();
            controller.containerObserver?.disconnect();
            controller.container.removeEventListener('wheel', onWheel);
            controller.container.removeEventListener('mousedown', onMouseDown);
            controller.container.removeEventListener('dblclick', onDoubleClick);
            controller.container.removeEventListener('load', handleContainerMutations, true);
            window.removeEventListener('resize', handleContainerMutations);
            window.removeEventListener('mousemove', onMouseMove);
            window.removeEventListener('mouseup', stopDragging);
            window.removeEventListener('mouseleave', stopDragging);
        };

        handleContainerMutations();
    }

    function scanForContainer() {
        const nextContainer = document.querySelector('[data-panzoom-container="true"]');
        if (!nextContainer) {
            return false;
        }

        bindContainer(nextContainer);
        return true;
    }

    function start() {
        scanForContainer();
        controller.documentObserver = new MutationObserver(scanForContainer);
        controller.documentObserver.observe(document.documentElement, { childList: true, subtree: true });
    }

    if (document.readyState === 'loading') {
        document.addEventListener('DOMContentLoaded', start, { once: true });
    } else {
        start();
    }
})();
"#;

pub const DRAW_SCRIPT: &str = r#"
(function () {
    if (window.__yodaDrawSetup) { return; }
    window.__yodaDrawSetup = true;

    // Previous/next image: arrow keys or W/S, without modifiers (so browser
    // shortcuts such as Cmd+S keep working).
    function isNavigationKey(event, arrow, letter) {
        if (event.ctrlKey || event.metaKey || event.altKey) { return false; }
        return event.key === arrow || event.key.toLowerCase() === letter;
    }

    function plainKey(event) {
        return !(event.ctrlKey || event.metaKey || event.altKey);
    }

    function clickKey(event, id) {
        const btn = document.getElementById(id);
        if (btn) { event.preventDefault(); btn.click(); }
    }

    // Route keyboard shortcuts to hidden Dioxus buttons so they work without
    // requiring explicit focus on any particular element.
    document.addEventListener('keydown', function (event) {
        // Ctrl/Cmd+Enter (mark reviewed & next) also works in the class dropdown.
        if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
            clickKey(event, 'yoda-key-review');
            return;
        }
        const tag = ((event.target || {}).tagName || '').toUpperCase();
        if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA') { return; }

        if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey
            && event.key.toLowerCase() === 'z') {
            clickKey(event, 'yoda-key-undo');
        } else if (plainKey(event) && event.key.toLowerCase() === 'g') {
            clickKey(event, event.shiftKey ? 'yoda-key-flag-prev' : 'yoda-key-flag-next');
        } else if (plainKey(event) && !event.shiftKey && event.key.toLowerCase() === 'c') {
            // Open the class dropdown of the selected object; type-ahead picks the class.
            const select = document.querySelector('.object-row.selected select:not([disabled])');
            if (select) {
                event.preventDefault();
                select.focus();
                try { select.showPicker(); } catch (error) { /* focus is enough */ }
            }
        } else if (event.key === 'Delete' || event.key === 'Backspace') {
            const btn = document.getElementById('yoda-key-delete');
            if (btn) { event.preventDefault(); btn.click(); }
        } else if (event.key === 'Escape') {
            const btn = document.getElementById('yoda-key-escape');
            if (btn) { event.preventDefault(); btn.click(); }
        } else if (isNavigationKey(event, 'ArrowDown', 's')) {
            const btn = document.getElementById('yoda-key-next');
            if (btn) { event.preventDefault(); btn.click(); }
        } else if (isNavigationKey(event, 'ArrowUp', 'w')) {
            const btn = document.getElementById('yoda-key-prev');
            if (btn) { event.preventDefault(); btn.click(); }
        } else if (event.key === 'Enter') {
            const btn = document.getElementById('yoda-key-enter');
            if (btn) { event.preventDefault(); btn.click(); }
        }
    });

    // After a class was picked, give the keys back to the shortcuts above.
    document.addEventListener('change', function (event) {
        if (event.target.closest && event.target.closest('.object-row')) {
            event.target.blur();
        }
    });
})();
"#;

const GALLERY_PAGE_SIZE: usize = 60;

const APP_CSS: &str = r#"
:root {
    color-scheme: dark;
    --bg: #161611;
    --panel: #242118;
    --panel-2: #2f2a1d;
    --panel-3: #3a3424;
    --line: #585038;
    --text: #e9dfc8;
    --muted: #b8ad90;
    --accent: #7f9f4b;
    --accent-soft: rgba(127, 159, 75, 0.22);
    --good: #9fbe65;
    --warn: #cf9c5a;
}
* { box-sizing: border-box; }
html, body { margin: 0; height: 100%; background: var(--bg); color: var(--text); font-family: "Segoe UI", "Inter", sans-serif; }
body { overflow: hidden; }
button, select { font: inherit; }
.app-shell { display: grid; grid-template-columns: 280px minmax(0, 1fr) 320px; height: 100vh; gap: 0; }
.panel { border-right: 1px solid var(--line); background: rgba(36, 33, 24, 0.9); backdrop-filter: blur(14px); min-height: 0; }
.panel.right { border-right: none; border-left: 1px solid var(--line); }
.panel-inner { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.section-title { padding: 16px 18px 10px; font-size: 11px; letter-spacing: 0.18em; text-transform: uppercase; color: var(--muted); }
.tree-scroll, .side-scroll { overflow: auto; min-height: 0; padding: 0 10px 14px; }
.tree-scroll { flex: 1 1 0; }
.classes-scroll, .objects-scroll { overflow: auto; min-height: 0; max-height: 50%; padding: 0 10px 14px; }
.tree-node { margin-left: var(--indent); }
.tree-row { width: 100%; display: flex; align-items: center; gap: 8px; border: 1px solid transparent; background: transparent; color: inherit; padding: 8px 10px; border-radius: 10px; text-align: left; cursor: pointer; }
.tree-thumb { width: 64px; height: 40px; object-fit: cover; border-radius: 6px; flex: none; background: rgba(233,223,200,0.06); }
.stats-panel { padding: 6px 10px; font-size: 12px; color: var(--muted); border-bottom: 1px solid var(--line); max-height: 30%; overflow-y: auto; }
.stats-panel table { width: 100%; border-collapse: collapse; }
.stats-panel td { padding: 2px 4px; }
.stats-panel td:last-child { text-align: right; }
.gallery { flex: 1 1 0; min-height: 0; overflow: auto; padding: 12px 16px; }
.gallery-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 10px; }
.gallery-tile { display: flex; flex-direction: column; gap: 4px; padding: 6px; border: 1px solid var(--line); border-radius: 10px; background: rgba(233,223,200,0.04); color: inherit; cursor: pointer; text-align: left; }
.gallery-tile:hover { background: rgba(233,223,200,0.09); }
.gallery-tile.selected { border-color: var(--accent); background: var(--accent-soft); }
.gallery-tile img { width: 100%; aspect-ratio: 16 / 10; object-fit: cover; border-radius: 6px; background: rgba(0,0,0,0.25); }
.gallery-tile span { font-size: 11px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.gallery-pager { display: flex; gap: 10px; align-items: center; justify-content: center; padding: 10px; font-size: 13px; }
.tree-row:hover { background: rgba(233,223,200,0.06); border-color: rgba(233,223,200,0.08); }
.tree-row.selected { background: var(--accent-soft); border-color: rgba(127, 159, 75, 0.42); }
.tree-arrow { width: 14px; text-align: center; color: var(--muted); }
.tree-icon { width: 18px; height: 18px; color: var(--muted); flex: none; }
.tree-label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.content { display: flex; flex-direction: column; min-width: 0; min-height: 0; }
.toolbar { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; padding: 14px 16px; border-bottom: 1px solid var(--line); background: rgba(22, 22, 17, 0.82); backdrop-filter: blur(10px); }
.toolbar-group { display: inline-flex; gap: 8px; align-items: center; padding: 6px; border-radius: 12px; background: rgba(233,223,200,0.04); border: 1px solid rgba(233,223,200,0.08); }
.toolbar button, .toolbar select { background: var(--panel-2); color: var(--text); border: 1px solid var(--line); border-radius: 10px; padding: 8px 12px; }
.toolbar button.active { background: var(--accent); border-color: var(--accent); }
.toolbar button:disabled, .toolbar select:disabled { opacity: 0.45; cursor: not-allowed; }
.status-pill { padding: 8px 12px; border-radius: 999px; font-size: 12px; border: 1px solid var(--line); background: rgba(233,223,200,0.04); }
.status-pill.locked { color: var(--warn); }
.status-pill.unlocked { color: var(--good); }
.viewport-wrap { flex: 1; min-height: 0; padding: 18px; overflow: hidden; position: relative; }
.view-lock { position: absolute; top: 28px; right: 28px; z-index: 5; display: inline-flex; align-items: center; gap: 6px; padding: 6px 10px; border-radius: 10px; border: 1px solid var(--line); background: rgba(36, 33, 24, 0.85); color: var(--muted); font-size: 12px; cursor: pointer; }
.view-lock:hover { color: var(--text); background: var(--panel-3); }
.view-lock.active { color: var(--text); background: var(--accent); border-color: var(--accent); }
.view-lock svg { width: 16px; height: 16px; flex: none; }
.section-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding-right: 12px; flex: none; }
.section-actions { display: flex; gap: 4px; }
.section-actions button { background: var(--panel-2); color: var(--text); border: 1px solid var(--line); border-radius: 6px; padding: 3px 7px; font-size: 11px; cursor: pointer; }
.section-actions button:hover { background: var(--panel-3); }
.section-actions button:disabled { opacity: 0.45; cursor: not-allowed; }
.viewport { min-height: 100%; border: 1px solid var(--line); border-radius: 22px; background: var(--panel); display: flex; align-items: center; justify-content: center; padding: 18px; position: relative; }
.canvas-stage { transform-origin: top left; will-change: transform; }
.canvas { position: relative; display: inline-block; line-height: 0; max-width: 100%; }
.canvas img.main-image { display: block; max-width: min(100%, 1100px); max-height: calc(100vh - 220px); border-radius: 18px; box-shadow: 0 30px 80px rgba(0,0,0,0.45); }
.canvas img.overlay-image { position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; }
.empty-state { max-width: 420px; text-align: center; color: var(--muted); }
.empty-state h2 { margin: 0 0 8px; color: var(--text); font-size: 28px; }
.empty-state p { margin: 0; line-height: 1.5; }
.status-bar { display: flex; flex-wrap: wrap; gap: 12px; padding: 12px 16px; border-top: 1px solid var(--line); color: var(--muted); background: rgba(22, 22, 17, 0.82); font-size: 12px; }
.legend-item, .object-row { display: flex; align-items: center; gap: 6px; padding: 5px 8px; margin-bottom: 4px; border-radius: 8px; background: rgba(233,223,200,0.04); border: 1px solid transparent; font-size: 12px; }
.object-row.selected { border-color: rgba(127, 159, 75, 0.42); background: var(--accent-soft); }
.swatch { width: 8px; height: 8px; border-radius: 999px; flex: none; }
.legend-name, .object-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; }
.legend-item button, .object-row button, .object-row select { background: var(--panel-2); color: var(--text); border: 1px solid var(--line); border-radius: 6px; padding: 3px 7px; font-size: 11px; }
.object-row button.ghost { background: transparent; }
.object-row button.delete { color: #ff8e8e; }
.stack-gap { height: 4px; }
.message { margin: 8px 16px 0; padding: 10px 12px; border-radius: 12px; font-size: 13px; }
.message.error { background: rgba(255, 88, 88, 0.12); border: 1px solid rgba(255, 88, 88, 0.2); color: #ff9f9f; }
.message.info { background: rgba(127, 159, 75, 0.18); border: 1px solid rgba(127, 159, 75, 0.34); color: #d8e7ba; }
@media (max-width: 1180px) {
  .app-shell { grid-template-columns: 240px minmax(0, 1fr); grid-template-rows: minmax(0, 1fr) 260px; }
  .panel.right { grid-column: 1 / span 2; border-left: none; border-top: 1px solid var(--line); }
}
@media (max-width: 860px) {
  .app-shell { grid-template-columns: 1fr; grid-template-rows: 220px minmax(0, 1fr) 260px; }
  .panel { border-right: none; border-bottom: 1px solid var(--line); }
  .panel.right { border-top: 1px solid var(--line); }
  .canvas img.main-image { max-height: 50vh; }
}
.filter-bar { padding: 8px 10px 4px; border-bottom: 1px solid var(--line); flex: none; max-height: 50%; overflow-y: auto; }
.filter-bar-header { display: flex; align-items: center; justify-content: space-between; margin-bottom: 6px; }
.filter-label { font-size: 11px; letter-spacing: 0.12em; text-transform: uppercase; color: var(--muted); }
.filter-clear { background: transparent; color: var(--warn); border: 1px solid rgba(207,156,90,0.3); border-radius: 8px; padding: 3px 8px; font-size: 11px; cursor: pointer; }
.filter-clear:hover { background: rgba(207,156,90,0.12); }
.filter-mode { display: flex; gap: 10px; margin-bottom: 6px; font-size: 12px; color: var(--muted); }
.filter-mode label { display: flex; align-items: center; gap: 4px; cursor: pointer; }
.filter-chips { display: flex; flex-wrap: wrap; gap: 5px; }
.filter-chip { display: inline-flex; align-items: center; gap: 6px; background: rgba(233,223,200,0.04); border: 1px solid var(--line); border-radius: 20px; padding: 4px 10px; font-size: 12px; cursor: pointer; color: inherit; }
.filter-chip:hover { background: rgba(233,223,200,0.08); }
.filter-chip.active { border-color: var(--accent); background: var(--accent-soft); }
.chip-swatch { width: 8px; height: 8px; border-radius: 50%; flex: none; }
.filter-active-badge { color: var(--accent); border-color: rgba(127, 159, 75, 0.42); }
.draw-hint { color: var(--muted); font-size: 12px; padding: 4px 8px; border-radius: 8px; background: rgba(233,223,200,0.04); border: 1px dashed var(--line); }
.draw-vertex-count { color: var(--good); font-size: 12px; padding: 4px 8px; font-variant-numeric: tabular-nums; }
.review-controls { display: flex; gap: 6px; margin: 0 10px 8px; flex: none; }
.review-button { display: inline-flex; align-items: center; background: var(--panel-2); color: var(--text); border: 1px solid var(--line); border-radius: 10px; padding: 6px 10px; font-size: 12px; cursor: pointer; }
.review-button:hover { background: var(--panel-3); }
.review-button.disabled, .review-button:disabled { opacity: 0.45; cursor: not-allowed; }
.review-button input { display: none; }
.review-button.reset { color: var(--warn); border-color: rgba(207,156,90,0.4); }
.review-warnings { margin: -4px 10px 8px; padding: 0 10px; font-size: 11px; color: var(--muted); cursor: help; flex: none; }
.review-badge { margin: 0 10px 8px; padding: 6px 10px; border-radius: 10px; font-size: 12px; color: var(--warn); background: rgba(207,156,90,0.10); border: 1px solid rgba(207,156,90,0.3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: none; }
.message.review { background: rgba(207,156,90,0.12); border: 1px solid rgba(207,156,90,0.34); color: #f0d3a8; max-height: 30vh; overflow: auto; flex: none; }
.review-title { font-size: 11px; letter-spacing: 0.12em; text-transform: uppercase; color: var(--warn); margin-bottom: 4px; }
.message.review ul { margin: 0; padding-left: 18px; }
.message.review li { white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.45; }
.review-status-bar { display: flex; align-items: center; gap: 8px; margin: 0 10px 8px; font-size: 12px; color: var(--muted); flex: none; }
.review-status-bar select { background: var(--panel-2); color: var(--text); border: 1px solid var(--line); border-radius: 8px; padding: 3px 6px; font-size: 12px; }
.tree-done { margin-left: auto; color: var(--good); flex: none; }
.object-row { flex-wrap: wrap; }
.object-row.flag-red { box-shadow: inset 3px 0 #ff453a; }
.object-row.flag-yellow { box-shadow: inset 3px 0 #ffd60a; }
.object-hint { flex-basis: 100%; padding-left: 14px; color: var(--muted); font-size: 11px; overflow-wrap: anywhere; }
/* Overlay sizes scale with --yoda-unit (image px per screen px, set by the pan/zoom script). */
.vertex-handle { r: calc(var(--yoda-unit, 1) * 5px); fill: #fff; stroke: #1f6feb; stroke-width: calc(var(--yoda-unit, 1) * 1.5px); cursor: move; }
.vertex-handle.selected { fill: #1f6feb; stroke: #fff; }
.edge-hit { stroke: transparent; stroke-width: calc(var(--yoda-unit, 1) * 10px); cursor: copy; }
.edit-outline { fill: none; stroke: #1f6feb; stroke-width: calc(var(--yoda-unit, 1) * 1.5px); }
.hint-box { fill: none; stroke-width: calc(var(--yoda-unit, 1) * 2.5px); stroke-dasharray: calc(var(--yoda-unit, 1) * 7px) calc(var(--yoda-unit, 1) * 4px); }
.hint-badge { r: calc(var(--yoda-unit, 1) * 9px); stroke: #161611; stroke-width: calc(var(--yoda-unit, 1) * 1.5px); }
.hint-mark { font: bold calc(var(--yoda-unit, 1) * 12px) sans-serif; fill: #161611; }
.hint.red .hint-box { stroke: #ff453a; }
.hint.red .hint-badge { fill: #ff453a; }
.hint.yellow .hint-box { stroke: #ffd60a; }
.hint.yellow .hint-badge { fill: #ffd60a; }
"#;

/// Radius in image-pixel space of the "click here to close" zone on the first draw vertex.
const CLOSE_ZONE_RADIUS: f32 = 18.0;

#[derive(Debug, Clone, Deserialize)]
struct LabelsResponse {
    image_path: String,
    label_path: String,
    width: u32,
    height: u32,
    labels: Vec<LabelObject>,
    /// Dataset-relative image path.
    #[serde(default)]
    image_rel: String,
    #[serde(default)]
    visit_started: u64,
    /// `None` when the server runs without sidecars.
    #[serde(default)]
    sidecar: Option<SidecarSummary>,
}

#[derive(Debug, Clone, Deserialize)]
struct ReviewStatusResponse {
    statuses: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize)]
struct MarkReviewedResponse {
    image_rel: String,
    status: String,
}

#[derive(Debug, Clone, Serialize)]
struct MarkReviewedRequest {
    visit_started: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct ClassMapResponse {
    class_map: HashMap<u32, String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ColorMapResponse {
    color_map: HashMap<u32, [u8; 3]>,
}

#[derive(Debug, Clone, Deserialize)]
struct ClassIndexResponse {
    entries: HashMap<String, Vec<u32>>,
    #[allow(dead_code)]
    all_class_ids: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize)]
struct ReviewResponse {
    enabled: bool,
    source: Option<String>,
    entries: Vec<ReviewEntryResponse>,
    #[serde(default)]
    warning_count: usize,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ErrorResponse {
    message: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ReviewEntryResponse {
    image_path: String,
    issues: Vec<String>,
}

/// Active review list (from `--review-csv` or uploaded in the UI).
#[derive(Debug, Clone, PartialEq)]
struct ReviewInfo {
    source: String,
    image_count: usize,
    /// First listed image (CSV order).
    first_image: Option<String>,
    /// Dataset-relative image path → issue descriptions, for every listed image.
    issues: HashMap<String, Vec<String>>,
    /// Number of problems found while reading the CSV, and the first few of them.
    warning_count: usize,
    warnings: Vec<String>,
}

impl ReviewInfo {
    fn warnings_tooltip(&self) -> String {
        let mut text = self.warnings.join("\n");
        let hidden = self.warning_count.saturating_sub(self.warnings.len());
        if hidden > 0 {
            text.push_str(&format!("\n... and {hidden} more (see server log)"));
        }
        text
    }
}

/// Signals that depend on which images the server shows (full dataset or a
/// review list). Refreshed together by [`refresh_dataset_view`].
#[derive(Clone, Copy)]
struct DatasetSignals {
    app_state: Signal<AppState>,
    flat_nodes: Signal<Vec<FlatNode>>,
    expanded_dirs: Signal<BTreeSet<u32>>,
    review: Signal<Option<ReviewInfo>>,
    selected_image_path: Signal<Option<String>>,
    tree_loading: Signal<bool>,
}

#[derive(Debug, Clone, Serialize)]
struct SaveLabelsRequest {
    labels: Vec<LabelObject>,
    edit: LabelEdit,
    visit_started: Option<u64>,
}

/// A pre-computed, flat row ready for rendering in the tree panel.
/// Only nodes currently visible (root level + inside expanded folders) are
/// included.  Cloned cheaply; fields kept intentionally small.
#[derive(Debug, Clone, PartialEq)]
struct VisibleRow {
    id: u32,
    name: String,
    kind: NodeKind,
    /// Absolute path string – passed directly to the image viewer.
    path: String,
    /// Visual indent level (0 = root).
    depth: usize,
    /// `true` when this is a folder that contains at least one child.
    has_children: bool,
    /// `true` when this folder is currently expanded.
    is_expanded: bool,
}

/// Response shape returned by `/api/tree/flat`.
#[derive(Debug, Clone, Deserialize)]
struct FlatIndexResponse {
    nodes: Vec<FlatNode>,
    #[allow(dead_code)]
    image_count: usize,
}

/// Build a `parent_id → [child_id, …]` lookup map from the flat node list.
/// The map is keyed by `Option<u32>` where `None` represents root-level nodes.
fn build_children_map(nodes: &[FlatNode]) -> HashMap<Option<u32>, Vec<u32>> {
    let mut map: HashMap<Option<u32>, Vec<u32>> = HashMap::new();
    for node in nodes {
        map.entry(node.parent_id).or_default().push(node.id);
    }
    map
}

fn collect_visible_rows(
    parent_id: Option<u32>,
    depth: usize,
    nodes: &[FlatNode],
    children_map: &HashMap<Option<u32>, Vec<u32>>,
    expanded: &std::collections::BTreeSet<u32>,
    result: &mut Vec<VisibleRow>,
) {
    let Some(children_ids) = children_map.get(&parent_id) else { return };
    for &child_id in children_ids {
        let Some(node) = nodes.get(child_id as usize) else { continue };
        let is_expanded = node.kind == NodeKind::Folder && expanded.contains(&child_id);
        let has_children =
            node.kind == NodeKind::Folder && children_map.contains_key(&Some(child_id));
        result.push(VisibleRow {
            id: child_id,
            name: node.name.clone(),
            kind: node.kind,
            path: node.path.clone(),
            depth,
            has_children,
            is_expanded,
        });
        if is_expanded {
            collect_visible_rows(
                Some(child_id),
                depth + 1,
                nodes,
                children_map,
                expanded,
                result,
            );
        }
    }
}

/// Compute the ordered list of rows that should be rendered in the tree panel.
fn compute_visible_rows(
    nodes: &[FlatNode],
    children_map: &HashMap<Option<u32>, Vec<u32>>,
    expanded: &std::collections::BTreeSet<u32>,
) -> Vec<VisibleRow> {
    let mut result = Vec::new();
    collect_visible_rows(None, 0, nodes, children_map, expanded, &mut result);
    result
}

/// Read-only inputs shared by every level of the filtered tree walk.
struct FilteredTree<'a> {
    nodes: &'a [FlatNode],
    children_map: &'a HashMap<Option<u32>, Vec<u32>>,
    matching_images: &'a std::collections::HashSet<u32>,
    matching_folders: &'a std::collections::HashSet<u32>,
    expanded_dirs: &'a std::collections::BTreeSet<u32>,
}

impl FilteredTree<'_> {
    /// Collect rows for the filtered tree view.
    ///
    /// When a class filter is active, only folders that contain matching images
    /// (directly or transitively) are shown. Empty folders are hidden. Expand/collapse
    /// state is respected: children are only rendered for expanded folders.
    fn collect_rows(
        &self,
        parent_id: Option<u32>,
        depth: usize,
        result: &mut Vec<VisibleRow>,
    ) {
        let Some(children_ids) = self.children_map.get(&parent_id) else { return };
        for &child_id in children_ids {
            let Some(node) = self.nodes.get(child_id as usize) else { continue };
            match node.kind {
                NodeKind::Image => {
                    if self.matching_images.contains(&child_id) {
                        result.push(VisibleRow {
                            id: child_id,
                            name: node.name.clone(),
                            kind: NodeKind::Image,
                            path: node.path.clone(),
                            depth,
                            has_children: false,
                            is_expanded: false,
                        });
                    }
                }
                NodeKind::Folder => {
                    if self.matching_folders.contains(&child_id) {
                        let has_children =
                            self.children_map.contains_key(&Some(child_id));
                        let is_expanded = self.expanded_dirs.contains(&child_id);
                        result.push(VisibleRow {
                            id: child_id,
                            name: node.name.clone(),
                            kind: NodeKind::Folder,
                            path: node.path.clone(),
                            depth,
                            has_children,
                            is_expanded,
                        });
                        if is_expanded {
                            self.collect_rows(Some(child_id), depth + 1, result);
                        }
                    }
                }
            }
        }
    }
}

/// One image in keyboard-navigation order.
#[derive(Debug, Clone, PartialEq)]
struct ImageStop {
    path: String,
    /// `false` when the class or status filter hides it; navigation skips it.
    matches_filter: bool,
}

/// Every image in the order the tree lists them, as if all folders were
/// expanded.
fn image_order(
    nodes: &[FlatNode],
    children_map: &HashMap<Option<u32>, Vec<u32>>,
    state: &AppState,
) -> Vec<ImageStop> {
    let children = |parent: Option<u32>| {
        children_map.get(&parent).into_iter().flatten().rev().copied()
    };
    let mut order = Vec::new();
    let mut stack: Vec<u32> = children(None).collect();
    while let Some(id) = stack.pop() {
        let Some(node) = nodes.get(id as usize) else {
            continue;
        };
        match node.kind {
            NodeKind::Folder => stack.extend(children(Some(id))),
            NodeKind::Image => order.push(ImageStop {
                path: node.path.clone(),
                matches_filter: state.image_matches_filter(&node.path),
            }),
        }
    }
    order
}

/// The image one step `forward` (or back) from `current`, skipping images
/// hidden by the class filter. `None` at either end. Without a current
/// image (or if it is not in the list), starts at the first / last image.
fn neighbor_image<'a>(
    order: &'a [ImageStop],
    current: Option<&str>,
    forward: bool,
) -> Option<&'a str> {
    let position =
        current.and_then(|path| order.iter().position(|stop| stop.path == path));
    let visible = |stop: &&ImageStop| stop.matches_filter;
    let found = match (position, forward) {
        (Some(index), true) => order[index + 1..].iter().find(visible),
        (Some(index), false) => order[..index].iter().rev().find(visible),
        (None, true) => order.iter().find(visible),
        (None, false) => order.iter().rev().find(visible),
    };
    found.map(|stop| stop.path.as_str())
}

/// Compute the tree rows shown when a class or status filter is active.
fn compute_filtered_rows(
    nodes: &[FlatNode],
    children_map: &HashMap<Option<u32>, Vec<u32>>,
    state: &AppState,
    expanded_dirs: &std::collections::BTreeSet<u32>,
) -> Vec<VisibleRow> {
    use std::collections::HashSet;

    // Collect matching image node IDs.
    let matching_image_ids: HashSet<u32> = nodes
        .iter()
        .filter(|node| {
            node.kind == NodeKind::Image && state.image_matches_filter(&node.path)
        })
        .map(|n| n.id)
        .collect();

    // Collect all ancestor folder IDs for those images.
    let mut matching_folder_ids: HashSet<u32> = HashSet::new();
    for &image_id in &matching_image_ids {
        let mut current = image_id;
        while let Some(parent_id) =
            nodes.get(current as usize).and_then(|node| node.parent_id)
        {
            if !matching_folder_ids.insert(parent_id) {
                break; // already processed this ancestor chain
            }
            current = parent_id;
        }
    }

    let mut result = Vec::new();
    FilteredTree {
        nodes,
        children_map,
        matching_images: &matching_image_ids,
        matching_folders: &matching_folder_ids,
        expanded_dirs,
    }
    .collect_rows(None, 0, &mut result);
    result
}

#[component]
pub fn RootApp() -> Element {
    rsx! {
        App {}
    }
}

#[component]
pub fn App(api_base: Option<String>) -> Element {
    let api_base = use_signal(|| api_base.unwrap_or_default());
    let app_state = use_signal(AppState::default);
    let flat_nodes = use_signal(Vec::<FlatNode>::new);
    let mut expanded_dirs = use_signal(std::collections::BTreeSet::<u32>::new);
    let color_map = use_signal(HashMap::<u32, (u8, u8, u8)>::new);
    let mut selected_image_path = use_signal(|| None::<String>);
    let tree_loading = use_signal(|| true);
    let image_loading = use_signal(|| false);
    let review = use_signal(|| None::<ReviewInfo>);
    let review_busy = use_signal(|| false);
    // Keep zoom and position when switching images (read by PAN_ZOOM_SCRIPT).
    let mut view_locked = use_signal(|| false);
    let dataset = DatasetSignals {
        app_state,
        flat_nodes,
        expanded_dirs,
        review,
        selected_image_path,
        tree_loading,
    };
    let mut search_query = use_signal(String::new);
    let mut refresh_tick = use_signal(|| 0u32);
    let mut show_stats = use_signal(|| false);
    let mut gallery_open = use_signal(|| false);
    let mut gallery_page = use_signal(|| 0usize);
    let mut stats = use_signal(|| None::<DatasetStats>);

    {
        let mut color_map = color_map;
        use_effect(move || {
            let api_base_value = api_base();
            let refresh = refresh_tick();
            spawn(async move {
                if refresh > 0
                    && let Err(error) = refresh_index(&api_base_value).await
                {
                    set_status_error(app_state, error);
                }
                refresh_dataset_view(&api_base_value, dataset).await;

                match fetch_class_map(&api_base_value).await {
                    Ok(class_map) => {
                        let effects = reduce_state(
                            app_state,
                            AppAction::ClassMapLoaded(class_map),
                        );
                        run_effects(api_base_value.clone(), app_state, effects);
                    }
                    Err(error) => set_status_error(app_state, error),
                }

                match fetch_color_map(&api_base_value).await {
                    Ok(map) => color_map.set(map),
                    Err(error) => set_status_error(app_state, error),
                }
            });
        });
    }

    let on_review_file = move |event: FormEvent| {
        let Some(file) = event.files().into_iter().next() else {
            return;
        };
        let api_base_value = api_base();
        let mut review_busy = review_busy;
        spawn(async move {
            review_busy.set(true);
            let result = match file.read_bytes().await {
                Ok(bytes) => {
                    upload_review_csv(&api_base_value, &file.name(), bytes.to_vec())
                        .await
                }
                Err(error) => Err(error.to_string()),
            };
            // Clear the picker so choosing the same (edited) file again fires.
            let _ = document::eval(
                "const input = document.getElementById('yoda-review-file'); if (input) input.value = '';",
            );
            match result {
                Ok(()) => refresh_dataset_view(&api_base_value, dataset).await,
                Err(error) => set_status_error(
                    app_state,
                    format!("Could not load review CSV: {error}"),
                ),
            }
            review_busy.set(false);
        });
    };
    let on_review_reset = move |_| {
        let api_base_value = api_base();
        let mut review_busy = review_busy;
        spawn(async move {
            review_busy.set(true);
            match clear_review(&api_base_value).await {
                Ok(()) => refresh_dataset_view(&api_base_value, dataset).await,
                Err(error) => set_status_error(
                    app_state,
                    format!("Could not reset review list: {error}"),
                ),
            }
            review_busy.set(false);
        });
    };

    {
        let selected_image_path = selected_image_path;
        let mut image_loading = image_loading;
        use_effect(move || {
            let Some(image_path) = selected_image_path() else {
                return;
            };

            let api_base_value = api_base();
            spawn(async move {
                image_loading.set(true);
                let result = fetch_labels(&api_base_value, &image_path).await;
                // Another image was selected meanwhile (e.g. holding a
                // navigation key): its own request applies its labels.
                if selected_image_path.peek().as_deref() != Some(image_path.as_str()) {
                    return;
                }
                match result {
                    Ok(response) => {
                        let sidecar = response.sidecar.unwrap_or_default();
                        let loaded = LoadedImage {
                            image_path: PathBuf::from(&response.image_path),
                            label_path: PathBuf::from(&response.label_path),
                            image_dimensions: yoda_app::ImageDimensions {
                                width: response.width,
                                height: response.height,
                            },
                            labels: response.labels,
                            visit_started: Some(response.visit_started),
                            hints: sidecar.hints,
                        };
                        let effects =
                            reduce_state(app_state, AppAction::ImageLoaded(loaded));
                        run_effects(api_base_value.clone(), app_state, effects);
                        if let Some(warning) = sidecar.warning {
                            set_status_error(app_state, warning);
                        }
                    }
                    Err(error) => {
                        // E.g. a label file that does not parse: show no labels
                        // (and save none) instead of the previous image's.
                        reduce_state(app_state, AppAction::ImageCleared);
                        set_status_error(app_state, error);
                    }
                }
                image_loading.set(false);
            });
        });
    }

    // children_map rebuilds only when flat_nodes changes; visible_rows/filtered_rows rebuild
    // when nodes, expanded state, or filter changes. All are pure client-side, no I/O.
    let children_map = use_memo(move || build_children_map(&flat_nodes.read()));
    let navigation_order = use_memo(move || {
        image_order(&flat_nodes.read(), &children_map.read(), &app_state.read())
    });
    // Select the previous/next image (keyboard), opening its folders.
    let step_image = move |forward: bool| {
        let current = selected_image_path.peek().clone();
        let order = navigation_order.read();
        let Some(next) = neighbor_image(&order, current.as_deref(), forward) else {
            return;
        };
        let next = next.to_owned();
        let ancestors = ancestor_folder_ids(&flat_nodes.peek(), Some(&next));
        let (mut expanded_dirs, mut selected_image_path) =
            (expanded_dirs, selected_image_path);
        if !ancestors.is_subset(&expanded_dirs.peek()) {
            expanded_dirs.write().extend(ancestors);
        }
        selected_image_path.set(Some(next));
    };
    // Sidecar review: mark the open image done, then open the next one.
    let mark_reviewed = move |_: Event<MouseData>| {
        let Some(image_path) = selected_image_path.peek().clone() else {
            return;
        };
        let Some(visit_started) = app_state.peek().visit_started else {
            return;
        };
        if app_state.peek().review_statuses.is_none() {
            return; // sidecars are off
        }
        let api_base_value = api_base();
        spawn(async move {
            match post_mark_reviewed(&api_base_value, &image_path, visit_started).await
            {
                Ok(response) => {
                    reduce_state(
                        app_state,
                        AppAction::ReviewStatusChanged {
                            image_path: response.image_rel,
                            status: response.status,
                        },
                    );
                    step_image(true);
                }
                Err(error) => set_status_error(
                    app_state,
                    format!("Could not mark the image reviewed: {error}"),
                ),
            }
        });
    };
    let selected_object = use_memo(move || app_state.read().selected_object_index);
    use_effect(move || {
        if selected_object().is_some() {
            let _ = document::eval(
                "requestAnimationFrame(() => document.querySelector('.object-row.selected')?.scrollIntoView({ block: 'nearest' }));",
            );
        }
    });
    // Keep the selected row visible, e.g. after keyboard navigation.
    use_effect(move || {
        if selected_image_path().is_some() {
            let _ = document::eval(
                "requestAnimationFrame(() => document.querySelector('.tree-row.selected')?.scrollIntoView({ block: 'nearest' }));",
            );
        }
    });
    let visible_rows = use_memo(move || {
        let nodes = flat_nodes.read();
        let map = children_map.read();
        let expanded = expanded_dirs.read();
        let state = app_state();
        let query = search_query.read().trim().to_lowercase();
        if !query.is_empty() {
            nodes
                .iter()
                .filter(|n| n.kind == NodeKind::Image)
                .filter(|n| n.path.to_lowercase().contains(&query))
                .filter(|n| state.image_matches_filter(&n.path))
                .take(500)
                .map(|n| VisibleRow {
                    id: n.id,
                    name: n.path.clone(),
                    kind: NodeKind::Image,
                    path: n.path.clone(),
                    depth: 0,
                    has_children: false,
                    is_expanded: false,
                })
                .collect()
        } else if !state.filter_active() {
            compute_visible_rows(&nodes, &map, &expanded)
        } else {
            compute_filtered_rows(&nodes, &map, &state, &expanded)
        }
    });

    // Ordered image paths matching the current search and class filter (tree order).
    let image_paths = use_memo(move || {
        let nodes = flat_nodes.read();
        let state = app_state();
        let query = search_query.read().trim().to_lowercase();
        nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Image)
            .filter(|n| query.is_empty() || n.path.to_lowercase().contains(&query))
            .filter(|n| state.image_matches_filter(&n.path))
            .map(|n| n.path.clone())
            .collect::<Vec<String>>()
    });
    let current_pos = selected_image_path()
        .and_then(|current| image_paths.read().iter().position(|p| *p == current));
    let image_total = image_paths.read().len();
    let page_count = image_total.div_ceil(GALLERY_PAGE_SIZE).max(1);
    let page = gallery_page().min(page_count - 1);

    let searching = !search_query.read().trim().is_empty();
    let state_value = app_state();
    let visible_labels = state_value.visible_labels();
    let overlay_data_uri =
        render_overlay_data_uri(&state_value, &color_map(), &visible_labels);
    let selected_image_src = state_value
        .current_image_path
        .as_ref()
        .map(|path| build_image_url(&api_base(), &path.to_string_lossy()));
    let image_stage_key = state_value
        .current_image_path
        .as_ref()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|| String::from("no-image"));
    let selected_image_path_value = selected_image_path();
    let class_ids =
        sorted_class_ids(&state_value.class_map, &state_value.current_labels);
    let class_options = class_ids
        .iter()
        .copied()
        .map(|class_id| {
            (
                class_id,
                state_value
                    .class_map
                    .get(&class_id)
                    .cloned()
                    .unwrap_or_else(|| format!("class {class_id}")),
            )
        })
        .collect::<Vec<_>>();
    let status_class = if state_value.is_locked() {
        "status-pill locked"
    } else {
        "status-pill unlocked"
    };
    let is_locked = state_value.is_locked();
    let is_unlocked = !is_locked;
    let image_name = state_value
        .current_image_path
        .as_ref()
        .and_then(|path| path.file_name().and_then(|name| name.to_str()))
        .unwrap_or("None")
        .to_string();
    let dimensions_text = state_value
        .image_dimensions
        .map(|dims| format!("{} x {}", dims.width, dims.height))
        .unwrap_or_else(|| String::from("-"));
    let mode_text = if state_value.is_locked() { "Viewer" } else { "Edit" };
    let review_progress = state_value.review_progress();
    let sidecars_on = state_value.review_statuses.is_some();
    let label_hints = state_value
        .label_hints()
        .into_iter()
        .map(|hint| hint.filter(|_| state_value.show_hints).cloned())
        .collect::<Vec<_>>();
    // Dashed boxes with a badge for red and yellow instances, over any class color.
    let hint_boxes = visible_labels
        .iter()
        .zip(&label_hints)
        .filter(|(label, _)| label.visible)
        .filter_map(|(label, hint)| match hint.as_ref()?.bucket.as_str() {
            "red" => Some((label.pixel_bbox, true)),
            "yellow" => Some((label.pixel_bbox, false)),
            _ => None,
        })
        .collect::<Vec<_>>();
    // The selected polygon gets vertex handles (edit mode, editing unlocked).
    let edit_polygon = state_value
        .selected_object_index
        .and_then(|index| visible_labels.iter().find(|label| label.index == index))
        .filter(|label| label.visible && label.label_type == LabelType::Polygon)
        .cloned();
    let review_value = review();
    let current_issues = review_value
        .as_ref()
        .zip(selected_image_path_value.as_ref())
        .and_then(|(review, path)| review.issues.get(path).cloned())
        .filter(|issues| !issues.is_empty());

    rsx! {
        document::Style { "{APP_CSS}" }
        script { "{PAN_ZOOM_SCRIPT}" }
        script { "{DRAW_SCRIPT}" }
        main { class: "app-shell",
            aside { class: "panel",
                div { class: "panel-inner",
                    div { class: "section-title", "Dataset" }
                    div { class: "review-controls",
                        label {
                            class: if review_busy() { "review-button disabled" } else { "review-button" },
                            title: "Show only the images listed in a CSV file (columns: image_path, label_path, issue)",
                            input {
                                id: "yoda-review-file",
                                r#type: "file",
                                accept: ".csv,text/csv",
                                disabled: review_busy(),
                                onchange: on_review_file,
                            }
                            if review_value.is_some() { "Load other CSV..." } else { "Load review CSV..." }
                        }
                        if review_value.is_some() {
                            button {
                                class: "review-button reset",
                                disabled: review_busy(),
                                title: "Show the full dataset again",
                                onclick: on_review_reset,
                                "Reset"
                            }
                        }
                    }
                    if let Some(review) = review_value.as_ref() {
                        div {
                            class: "review-badge",
                            title: "Only images listed in {review.source} are shown",
                            "Review list: {review.source} ({review.image_count} "
                            if review.image_count == 1 { "image)" } else { "images)" }
                        }
                        if review.warning_count > 0 {
                            div {
                                class: "review-warnings",
                                title: review.warnings_tooltip(),
                                "{review.warning_count} CSV "
                                if review.warning_count == 1 { "row was" } else { "rows were" }
                                " skipped or adjusted (hover for details)"
                            }
                        }
                    }
                    if sidecars_on {
                        div { class: "review-status-bar",
                            select {
                                title: "Show images by sidecar review status",
                                value: match state_value.status_filter {
                                    StatusFilter::All => "all",
                                    StatusFilter::Todo => "todo",
                                    StatusFilter::Done => "done",
                                },
                                onchange: move |event| {
                                    let filter = match event.value().as_str() {
                                        "todo" => StatusFilter::Todo,
                                        "done" => StatusFilter::Done,
                                        _ => StatusFilter::All,
                                    };
                                    reduce_state(app_state, AppAction::SetStatusFilter(filter));
                                },
                                option { value: "all", "All" }
                                option { value: "todo", "To do" }
                                option { value: "done", "Done" }
                            }
                            if let Some((done, total)) = review_progress {
                                span { title: "Reviewed images: done / (to do + done)", "{done} / {total} reviewed" }
                            }
                        }
                    }
                    ClassFilterBar {
                        class_map: state_value.class_map.clone(),
                        color_map: color_map(),
                        filter_classes: state_value.filter_classes.clone(),
                        filter_mode: state_value.filter_mode,
                        ontoggle_class: move |class_id: u32| {
                            let selected = !app_state().filter_classes.contains(&class_id);
                            let effects = reduce_state(app_state, AppAction::SetFilterClass { class_id, selected });
                            run_effects(api_base(), app_state, effects);
                        },
                        onset_mode: move |mode: FilterMode| {
                            let effects = reduce_state(app_state, AppAction::SetFilterMode(mode));
                            run_effects(api_base(), app_state, effects);
                        },
                        onclear: move |_| {
                            let effects = reduce_state(app_state, AppAction::ClearClassFilter);
                            run_effects(api_base(), app_state, effects);
                        },
                    }
                    div { class: "filter-bar-header",
                        input {
                            r#type: "search",
                            placeholder: "Search file name (max 500 results)",
                            value: "{search_query}",
                            oninput: move |e| search_query.set(e.value()),
                        }
                        button {
                            class: "filter-clear",
                            title: "Rescan images and label files",
                            onclick: move |_| refresh_tick += 1,
                            "⟳ Refresh"
                        }
                    }
                    button {
                        class: "filter-clear",
                        onclick: move |_| {
                            let open = !show_stats();
                            show_stats.set(open);
                            if open {
                                let base = api_base();
                                spawn(async move {
                                    if let Ok(value) = fetch_json::<DatasetStats>(&base, "/api/stats").await {
                                        stats.set(Some(value));
                                    }
                                });
                            }
                        },
                        if show_stats() { "▾ Stats" } else { "▸ Stats" }
                    }
                    if show_stats() {
                        if let Some(value) = stats() {
                            div { class: "stats-panel",
                                table {
                                    tr { td { "Images" } td { "{value.images}" } }
                                    tr { td { "Unlabeled" } td { "{value.unlabeled}" } }
                                    for (class_id, count) in value.images_per_class.iter().copied() {
                                        {
                                            let name = app_state()
                                                .class_map
                                                .get(&class_id)
                                                .cloned()
                                                .unwrap_or_else(|| format!("class {class_id}"));
                                            rsx! {
                                                tr { key: "stat-{class_id}",
                                                    td { "{name}" }
                                                    td { "{count}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if tree_loading() {
                        div { class: "message info", "Loading dataset tree..." }
                    }
                    div { class: "tree-scroll",
                        for row in visible_rows().into_iter() {
                            FlatNodeView {
                                key: "{row.id}",
                                title: review_value
                                    .as_ref()
                                    .and_then(|review| review.issues.get(&row.path))
                                    .map(|issues| issues.join("\n")),
                                done: state_value
                                    .review_statuses
                                    .as_ref()
                                    .and_then(|statuses| statuses.get(&row.path))
                                    .is_some_and(|status| status == "done"),
                                thumbnail_url: (searching && row.kind == NodeKind::Image).then(|| {
                                    build_endpoint(
                                        &api_base(),
                                        &format!(
                                            "/api/image/thumbnail?image_path={}&size=128",
                                            urlencoding::encode(&row.path)
                                        ),
                                    )
                                }),
                                row,
                                selected_image_path: selected_image_path_value.clone(),
                                ontoggle: move |node_id: u32| {
                                    let mut dirs = expanded_dirs.write();
                                    if dirs.contains(&node_id) {
                                        dirs.remove(&node_id);
                                    } else {
                                        dirs.insert(node_id);
                                    }
                                },
                                onselect: move |image_path: String| {
                                    selected_image_path.set(Some(image_path));
                                },
                            }
                        }
                    }
                }
            }

            section { class: "content",
                div { class: "toolbar",
                    div { class: "toolbar-group",
                        button {
                            title: "Previous image",
                            disabled: current_pos == Some(0),
                            onclick: move |_| {
                                let list = image_paths.read();
                                let target = match current_pos {
                                    Some(i) if i > 0 => list.get(i - 1),
                                    Some(_) => None,
                                    None => list.last(),
                                };
                                if let Some(path) = target {
                                    selected_image_path.set(Some(path.clone()));
                                }
                            },
                            "◀ Prev"
                        }
                        button {
                            title: "Next image",
                            disabled: current_pos.is_some_and(|i| i + 1 >= image_total),
                            onclick: move |_| {
                                let list = image_paths.read();
                                let target = match current_pos {
                                    Some(i) => list.get(i + 1),
                                    None => list.first(),
                                };
                                if let Some(path) = target {
                                    selected_image_path.set(Some(path.clone()));
                                }
                            },
                            "Next ▶"
                        }
                        if let Some(i) = current_pos {
                            span { class: "status-pill", "{i + 1} / {image_total}" }
                        }
                        button {
                            class: if gallery_open() { "active" } else { "" },
                            onclick: move |_| {
                                if !gallery_open() {
                                    let target = current_pos.unwrap_or(0) / GALLERY_PAGE_SIZE;
                                    gallery_page.set(target);
                                }
                                gallery_open.set(!gallery_open());
                            },
                            "Gallery"
                        }
                    }
                    div { class: "toolbar-group",
                        button {
                            class: if state_value.show_segmask { "active" } else { "" },
                            onclick: move |_| {
                                let effects = reduce_state(app_state, AppAction::ToggleSegmask);
                                run_effects(api_base(), app_state, effects);
                            },
                            "Mask"
                        }
                        button {
                            class: if state_value.show_bbox { "active" } else { "" },
                            onclick: move |_| {
                                let effects = reduce_state(app_state, AppAction::ToggleBbox);
                                run_effects(api_base(), app_state, effects);
                            },
                            "BBox"
                        }
                        button {
                            class: if state_value.show_class_id { "active" } else { "" },
                            onclick: move |_| {
                                let effects = reduce_state(app_state, AppAction::ToggleClassId);
                                run_effects(api_base(), app_state, effects);
                            },
                            "Class ID"
                        }
                        button {
                            class: if state_value.show_class_name { "active" } else { "" },
                            onclick: move |_| {
                                let effects = reduce_state(app_state, AppAction::ToggleClassName);
                                run_effects(api_base(), app_state, effects);
                            },
                            "Class Name"
                        }
                        if sidecars_on {
                            button {
                                class: if state_value.show_hints { "active" } else { "" },
                                title: "Show review hints: red and yellow instances are marked (G / Shift+G to jump between them)",
                                onclick: move |_| {
                                    reduce_state(app_state, AppAction::ToggleHints);
                                },
                                "Hints"
                            }
                        }
                    }
                    if sidecars_on && selected_image_src.is_some() {
                        div { class: "toolbar-group",
                            button {
                                title: "Mark this image reviewed and open the next one (Ctrl+Enter / Cmd+Enter)",
                                disabled: state_value.visit_started.is_none(),
                                onclick: mark_reviewed,
                                "Mark reviewed & next"
                            }
                        }
                    }
                    div { class: "toolbar-group",
                        button {
                            onclick: move |_| {
                                let next_mode = if app_state().is_locked() { AccessMode::Unlocked } else { AccessMode::Locked };
                                let effects = reduce_state(app_state, AppAction::SetAccessMode(next_mode));
                                run_effects(api_base(), app_state, effects);
                            },
                            if state_value.is_locked() { "Unlock Editing" } else { "Lock Editing" }
                        }
                        span { class: status_class, if state_value.is_locked() { "Locked" } else { "Unlocked" } }
                    }
                    if is_unlocked {
                        div { class: "toolbar-group",
                            button {
                                class: if state_value.interaction_mode == InteractionMode::Draw { "active" } else { "" },
                                onclick: move |_| {
                                    let next = if app_state().interaction_mode == InteractionMode::Draw {
                                        InteractionMode::Edit
                                    } else {
                                        InteractionMode::Draw
                                    };
                                    let effects = reduce_state(app_state, AppAction::SetInteractionMode(next));
                                    run_effects(api_base(), app_state, effects);
                                },
                                "Draw Polygon"
                            }
                            button {
                                title: "Undo the last label edit on this image (Ctrl+Z / Cmd+Z)",
                                disabled: state_value.undo_stack.is_empty(),
                                onclick: move |_| {
                                    let effects = reduce_state(app_state, AppAction::Undo);
                                    run_effects(api_base(), app_state, effects);
                                },
                                "Undo"
                            }
                            select {
                                value: "{state_value.drawing_class_id}",
                                onchange: move |event| {
                                    if let Ok(class_id) = event.value().parse::<u32>() {
                                        let effects = reduce_state(app_state, AppAction::SetDrawClassId(class_id));
                                        run_effects(api_base(), app_state, effects);
                                    }
                                },
                                for (class_id, label) in class_options.iter().cloned() {
                                    option { value: "{class_id}", "{label}" }
                                }
                            }
                        }
                        if state_value.interaction_mode == InteractionMode::Draw {
                            span { class: "draw-vertex-count",
                                "{state_value.drawing_vertices.len()} pts"
                            }
                            button {
                                disabled: state_value.drawing_vertices.len() < 3,
                                onclick: move |_| {
                                    let effects = reduce_state(app_state, AppAction::FinishDrawing);
                                    run_effects(api_base(), app_state, effects);
                                },
                                "Finish (Enter)"
                            }
                            button {
                                onclick: move |_| {
                                    let effects = reduce_state(app_state, AppAction::CancelDrawing);
                                    run_effects(api_base(), app_state, effects);
                                },
                                "Cancel (Esc)"
                            }
                        }
                    }
                    if image_loading() {
                        span { class: "status-pill", "Loading image..." }
                    }
                    // Hidden virtual buttons for global keyboard shortcuts (clicked by DRAW_SCRIPT).
                    button {
                        id: "yoda-key-delete",
                        style: "display:none;",
                        onclick: move |_| {
                            let effects = reduce_state(app_state, AppAction::DeleteSelectedLabel);
                            run_effects(api_base(), app_state, effects);
                        }
                    }
                    button {
                        id: "yoda-key-escape",
                        style: "display:none;",
                        onclick: move |_| {
                            let effects = reduce_state(app_state, AppAction::CancelDrawing);
                            run_effects(api_base(), app_state, effects);
                        }
                    }
                    button {
                        id: "yoda-key-next",
                        style: "display:none;",
                        onclick: move |_| step_image(true),
                    }
                    button {
                        id: "yoda-key-prev",
                        style: "display:none;",
                        onclick: move |_| step_image(false),
                    }
                    button {
                        id: "yoda-key-undo",
                        style: "display:none;",
                        onclick: move |_| {
                            let effects = reduce_state(app_state, AppAction::Undo);
                            run_effects(api_base(), app_state, effects);
                        }
                    }
                    button {
                        id: "yoda-key-review",
                        style: "display:none;",
                        onclick: mark_reviewed,
                    }
                    button {
                        id: "yoda-key-flag-next",
                        style: "display:none;",
                        onclick: move |_| {
                            reduce_state(app_state, AppAction::SelectFlagged { forward: true });
                        }
                    }
                    button {
                        id: "yoda-key-flag-prev",
                        style: "display:none;",
                        onclick: move |_| {
                            reduce_state(app_state, AppAction::SelectFlagged { forward: false });
                        }
                    }
                    button {
                        id: "yoda-key-enter",
                        style: "display:none;",
                        onclick: move |_| {
                            let effects = reduce_state(app_state, AppAction::FinishDrawing);
                            run_effects(api_base(), app_state, effects);
                        }
                    }
                }

                if let Some(error_text) = state_value.status.error_text.clone() {
                    div { class: "message error", "{error_text}" }
                }
                if let Some(status_text) = state_value.status.status_text.clone() {
                    div { class: "message info", "{status_text}" }
                }
                if let Some(issues) = current_issues {
                    div { class: "message review",
                        div { class: "review-title",
                            if issues.len() == 1 { "Issue" } else { "Issues ({issues.len()})" }
                        }
                        ul {
                            for (position, issue) in issues.into_iter().enumerate() {
                                li { key: "{position}", "{issue}" }
                            }
                        }
                    }
                }

                if gallery_open() {
                    div { class: "gallery",
                        div { class: "gallery-pager",
                            button {
                                disabled: page == 0,
                                onclick: move |_| gallery_page.set(page.saturating_sub(1)),
                                "◀"
                            }
                            span { "Page {page + 1} / {page_count} · {image_total} images" }
                            button {
                                disabled: page + 1 >= page_count,
                                onclick: move |_| gallery_page.set(page + 1),
                                "▶"
                            }
                        }
                        div { class: "gallery-grid",
                            for path in image_paths.read().iter().skip(page * GALLERY_PAGE_SIZE).take(GALLERY_PAGE_SIZE).cloned() {
                                {
                                    let src = build_endpoint(
                                        &api_base(),
                                        &format!(
                                            "/api/image/thumbnail?image_path={}&size=256",
                                            urlencoding::encode(&path)
                                        ),
                                    );
                                    let is_selected = selected_image_path_value.as_deref() == Some(path.as_str());
                                    let label = path.rsplit('/').next().unwrap_or(&path).to_owned();
                                    let click_path = path.clone();
                                    rsx! {
                                        button {
                                            key: "{path}",
                                            class: if is_selected { "gallery-tile selected" } else { "gallery-tile" },
                                            title: "{path}",
                                            onclick: move |_| {
                                                selected_image_path.set(Some(click_path.clone()));
                                                gallery_open.set(false);
                                            },
                                            img { src: "{src}", loading: "lazy" }
                                            span { "{label}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else {
                div { class: "viewport-wrap",
                    button {
                        class: if view_locked() { "view-lock active" } else { "view-lock" },
                        title: if view_locked() {
                            "Zoom and position are kept when switching images. Click to reset them for each image again."
                        } else {
                            "Click to keep zoom and position when switching images (e.g. to compare the same spot)."
                        },
                        onclick: move |_| view_locked.toggle(),
                        LockIcon { locked: view_locked() }
                        if view_locked() { "View locked" } else { "Lock view" }
                    }
                    div {
                        class: "viewport",
                        "data-panzoom-container": "true",
                        "data-view-lock": if view_locked() { "true" } else { "false" },
                        "data-edit-mode": if is_locked { "locked" } else { "unlocked" },
                        "data-draw-mode": if state_value.interaction_mode == InteractionMode::Draw { "true" } else { "false" },
                        if let Some(image_src) = selected_image_src {
                            div { class: "canvas-stage", "data-panzoom-stage": "true", "data-image-key": image_stage_key,
                                div { class: "canvas",
                                    img { class: "main-image", src: image_src, alt: "Selected dataset image" }
                                    if let Some(overlay_src) = overlay_data_uri {
                                        img { class: "overlay-image", src: overlay_src, alt: "Label overlay" }
                                    }
                                    if let Some(dims) = state_value.image_dimensions.filter(|_| !hint_boxes.is_empty()) {
                                        HintLayer {
                                            boxes: hint_boxes.clone(),
                                            image_width: dims.width,
                                            image_height: dims.height,
                                        }
                                    }
                                    if is_unlocked {
                                        if let Some(dims) = state_value.image_dimensions {
                                            CanvasOverlay {
                                                labels: visible_labels.clone(),
                                                image_width: dims.width,
                                                image_height: dims.height,
                                                interaction_mode: state_value.interaction_mode,
                                                drawing_vertices: state_value.drawing_vertices.clone(),
                                                edit_polygon: edit_polygon.clone(),
                                                selected_vertex: state_value.selected_vertex,
                                                onselectvertex: move |vertex: usize| {
                                                    reduce_state(app_state, AppAction::SelectVertex(Some(vertex)));
                                                },
                                                onmovevertex: move |(vertex, point): (usize, Point)| {
                                                    let Some(label_index) = app_state.peek().selected_object_index else { return };
                                                    let effects = reduce_state(app_state, AppAction::MoveVertex { label_index, vertex, point });
                                                    run_effects(api_base(), app_state, effects);
                                                },
                                                oninsertvertex: move |(at, point): (usize, Point)| {
                                                    let Some(label_index) = app_state.peek().selected_object_index else { return };
                                                    let effects = reduce_state(app_state, AppAction::InsertVertex { label_index, at, point });
                                                    run_effects(api_base(), app_state, effects);
                                                },
                                                onselect: move |label_idx: usize| {
                                                    let effects = reduce_state(app_state, AppAction::ToggleSelection { label_index: Some(label_idx) });
                                                    run_effects(api_base(), app_state, effects);
                                                },
                                                onaddvertex: move |point: Point| {
                                                    let effects = reduce_state(app_state, AppAction::AddDrawingVertex(point));
                                                    run_effects(api_base(), app_state, effects);
                                                },
                                                onfinishdrawing: move |_| {
                                                    let effects = reduce_state(app_state, AppAction::FinishDrawing);
                                                    run_effects(api_base(), app_state, effects);
                                                },
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "empty-state",
                                h2 { "Viewer Shell Ready" }
                                if review_value.is_some() {
                                    p { "Select an image from the review list on the left to see its labels and the issues reported for it." }
                                } else {
                                    p { "Expand the dataset tree on the left and select an image to load labels, metadata, and overlays from the Rust backend." }
                                }
                            }
                        }
                    }
                }

                div { class: "status-bar",
                    span { "Image: {image_name}" }
                    span { "Dimensions: {dimensions_text}" }
                    span { "Objects: {state_value.status.object_count}" }
                    span { "Mode: {mode_text}" }
                    if !state_value.filter_classes.is_empty() {
                        {
                            let filter_names = state_value.filter_classes.iter()
                                .map(|id| state_value.class_map.get(id)
                                    .cloned()
                                    .unwrap_or_else(|| format!("class {id}")))
                                .collect::<Vec<_>>()
                                .join(", ");
                            rsx! {
                                span {
                                    class: "status-pill filter-active-badge",
                                    "Filter: {filter_names}"
                                    button {
                                        style: "background:transparent;border:none;color:inherit;cursor:pointer;padding:0 0 0 6px;",
                                        onclick: move |_| {
                                            let effects = reduce_state(app_state, AppAction::ClearClassFilter);
                                            run_effects(api_base(), app_state, effects);
                                        },
                                        "×"
                                    }
                                }
                            }
                        }
                    }
                }
                }
            }

            aside { class: "panel right",
                div { class: "panel-inner",
                    div { class: "section-header",
                        div { class: "section-title", "Classes" }
                        div { class: "section-actions",
                            button {
                                disabled: state_value.hidden_classes.is_empty(),
                                onclick: move |_| {
                                    let effects = reduce_state(app_state, AppAction::SetAllClassesVisibility(true));
                                    run_effects(api_base(), app_state, effects);
                                },
                                "Show all"
                            }
                            button {
                                disabled: class_ids.iter().all(|class_id| state_value.hidden_classes.contains(class_id)),
                                onclick: move |_| {
                                    let effects = reduce_state(app_state, AppAction::SetAllClassesVisibility(false));
                                    run_effects(api_base(), app_state, effects);
                                },
                                "Hide all"
                            }
                        }
                    }
                    div { class: "classes-scroll",
                        for class_id in class_ids.iter().copied() {
                            ClassLegendRow {
                                key: "legend-{class_id}",
                                class_id: class_id,
                                class_name: state_value.class_map.get(&class_id).cloned().unwrap_or_else(|| format!("class {class_id}")),
                                rgb: color_map().get(&class_id).copied().unwrap_or_else(|| yoda_core::default_color_for_class(class_id)),
                                hidden: state_value.hidden_classes.contains(&class_id),
                                ontoggle: move |cid: u32| {
                                    let currently_hidden = app_state().hidden_classes.contains(&cid);
                                    let effects = reduce_state(app_state, AppAction::SetClassVisibility {
                                        class_id: cid,
                                        visible: currently_hidden,
                                    });
                                    run_effects(api_base(), app_state, effects);
                                }
                            }
                        }
                    }
                    div { class: "section-title", "Objects" }
                    div { class: "objects-scroll",
                        for (label, hint) in state_value.current_labels.iter().cloned().zip(label_hints.iter().cloned()) {
                            ObjectRow {
                                key: "object-{label.index}",
                                hint,
                                label: label.clone(),
                                class_name: state_value.class_map.get(&label.class_id).cloned().unwrap_or_else(|| format!("class {}", label.class_id)),
                                rgb: color_map().get(&label.class_id).copied().unwrap_or_else(|| yoda_core::default_color_for_class(label.class_id)),
                                is_selected: state_value.selected_object_index == Some(label.index),
                                is_hidden_by_class: state_value.hidden_classes.contains(&label.class_id),
                                lock_state: state_value.access_mode,
                                class_options: class_options.clone(),
                                onselect: move |index: usize| {
                                    let effects = reduce_state(app_state, AppAction::ToggleSelection { label_index: Some(index) });
                                    run_effects(api_base(), app_state, effects);
                                },
                                ontoggle_visibility: move |index: usize| {
                                    let visible = app_state()
                                        .current_labels
                                        .iter()
                                        .find(|label| label.index == index)
                                        .map(|label| !label.visible)
                                        .unwrap_or(true);
                                    let effects = reduce_state(app_state, AppAction::SetObjectVisibility { label_index: index, visible });
                                    run_effects(api_base(), app_state, effects);
                                },
                                onchange_class: move |payload: (usize, u32)| {
                                    let effects = reduce_state(app_state, AppAction::ChangeLabelClass {
                                        label_index: payload.0,
                                        class_id: payload.1,
                                    });
                                    run_effects(api_base(), app_state, effects);
                                },
                                ondelete: move |index: usize| {
                                    let effects = reduce_state(app_state, AppAction::DeleteLabel { label_index: index });
                                    run_effects(api_base(), app_state, effects);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ClassFilterBar(
    class_map: HashMap<u32, String>,
    color_map: HashMap<u32, (u8, u8, u8)>,
    filter_classes: BTreeSet<u32>,
    filter_mode: FilterMode,
    ontoggle_class: EventHandler<u32>,
    onset_mode: EventHandler<FilterMode>,
    onclear: EventHandler<()>,
) -> Element {
    if class_map.is_empty() {
        return rsx! { Fragment {} };
    }

    let is_active = !filter_classes.is_empty();
    let mut sorted_class_ids: Vec<u32> = class_map.keys().copied().collect();
    sorted_class_ids.sort_unstable();

    rsx! {
        div { class: "filter-bar",
            div { class: "filter-bar-header",
                span { class: "filter-label", "Filter" }
                if is_active {
                    button {
                        class: "filter-clear",
                        onclick: move |_| onclear.call(()),
                        "× Clear"
                    }
                }
            }
            div { class: "filter-mode",
                label {
                    input {
                        r#type: "radio",
                        name: "filter-mode",
                        checked: filter_mode == FilterMode::Any,
                        onchange: move |_| onset_mode.call(FilterMode::Any),
                    }
                    " Any"
                }
                label {
                    input {
                        r#type: "radio",
                        name: "filter-mode",
                        checked: filter_mode == FilterMode::All,
                        onchange: move |_| onset_mode.call(FilterMode::All),
                    }
                    " All"
                }
            }
            div { class: "filter-chips",
                for class_id in sorted_class_ids.into_iter() {
                    {
                        let name = class_map.get(&class_id).cloned().unwrap_or_else(|| format!("class {class_id}"));
                        let is_selected = filter_classes.contains(&class_id);
                        let rgb = color_map.get(&class_id).copied().unwrap_or_else(|| yoda_core::default_color_for_class(class_id));
                        let color_str = format!("rgb({},{},{})", rgb.0, rgb.1, rgb.2);
                        rsx! {
                            if is_selected {
                                button {
                                    key: "chip-{class_id}",
                                    class: "filter-chip active",
                                    style: "border-color: {color_str}; background: {color_str}22;",
                                    onclick: move |_| ontoggle_class.call(class_id),
                                    div { class: "chip-swatch", style: "background: {color_str}" }
                                    span { "{name}" }
                                }
                            } else {
                                button {
                                    key: "chip-{class_id}",
                                    class: "filter-chip",
                                    onclick: move |_| ontoggle_class.call(class_id),
                                    div { class: "chip-swatch", style: "background: {color_str}" }
                                    span { "{name}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn FlatNodeView(
    row: VisibleRow,
    /// Tooltip (issue descriptions in review mode).
    title: Option<String>,
    /// Sidecar review status is `done`.
    done: bool,
    selected_image_path: Option<String>,
    ontoggle: EventHandler<u32>,
    onselect: EventHandler<String>,
    thumbnail_url: Option<String>,
) -> Element {
    let is_selected = row.kind == NodeKind::Image
        && selected_image_path.as_deref() == Some(row.path.as_str());
    let row_class = if is_selected { "tree-row selected" } else { "tree-row" };
    let indent_px = row.depth * 16;
    let arrow = match row.kind {
        NodeKind::Folder => {
            if row.has_children {
                if row.is_expanded { "▾" } else { "▸" }
            } else {
                "·"
            }
        }
        NodeKind::Image => " ",
    };
    let icon = match row.kind {
        NodeKind::Folder => NodeIcon::Folder,
        NodeKind::Image => NodeIcon::Image,
    };
    let node_id = row.id;
    let path = row.path.clone();
    let is_folder = row.kind == NodeKind::Folder;

    rsx! {
        div {
            class: "tree-node",
            style: "--indent: {indent_px}px;",
            button {
                class: row_class,
                title,
                onclick: move |_| {
                    if is_folder {
                        ontoggle.call(node_id);
                    } else {
                        onselect.call(path.clone());
                    }
                },
                span { class: "tree-arrow", "{arrow}" }
                if let Some(src) = thumbnail_url {
                    img { class: "tree-thumb", src: "{src}", loading: "lazy" }
                } else {
                    TreeNodeIcon { icon }
                }
                span { class: "tree-label", "{row.name}" }
                if done {
                    span { class: "tree-done", title: "Reviewed", "✓" }
                }
            }
        }
    }
}

#[component]
fn ClassLegendRow(
    class_id: u32,
    class_name: String,
    rgb: (u8, u8, u8),
    hidden: bool,
    ontoggle: EventHandler<u32>,
) -> Element {
    let color = format!("rgb({},{},{})", rgb.0, rgb.1, rgb.2);
    rsx! {
        div { class: "legend-item",
            div { class: "swatch", style: "background: {color};" }
            div { class: "legend-name", "{class_name}" }
            button { onclick: move |_| ontoggle.call(class_id), if hidden { "Show" } else { "Hide" } }
        }
    }
}

#[component]
fn ObjectRow(
    label: LabelObject,
    /// Review hint from the sidecar, if the label matches one.
    hint: Option<InstanceHint>,
    class_name: String,
    rgb: (u8, u8, u8),
    is_selected: bool,
    is_hidden_by_class: bool,
    lock_state: AccessMode,
    class_options: Vec<(u32, String)>,
    onselect: EventHandler<usize>,
    ontoggle_visibility: EventHandler<usize>,
    onchange_class: EventHandler<(usize, u32)>,
    ondelete: EventHandler<usize>,
) -> Element {
    let color = format!("rgb({},{},{})", rgb.0, rgb.1, rgb.2);
    let flag = match hint.as_ref().map(|hint| hint.bucket.as_str()) {
        Some("red") => " flag-red",
        Some("yellow") => " flag-yellow",
        _ => "",
    };
    let row_class =
        format!("object-row{}{flag}", if is_selected { " selected" } else { "" });
    let hint_text = hint.map(|hint| {
        let mut parts = vec![hint.bucket];
        parts.extend(hint.p_correct.map(|p| format!("p {p:.2}")));
        if !hint.reasons.is_empty() {
            parts.push(hint.reasons.join(", "));
        }
        parts.extend(hint.alt_class.map(|alt| format!("alt: {alt}")));
        parts.join(" · ")
    });
    let object_kind = match label.label_type {
        yoda_core::LabelType::Bbox => "bbox",
        yoda_core::LabelType::Polygon => "polygon",
    };

    rsx! {
        div {
            class: row_class,
            onclick: move |_| onselect.call(label.index),
            div { class: "swatch", style: "background: {color};" }
            button {
                class: "ghost",
                onclick: move |event| {
                    event.stop_propagation();
                    ontoggle_visibility.call(label.index);
                },
                if label.visible && !is_hidden_by_class { "Visible" } else { "Hidden" }
            }
            div { class: "object-name", "#{label.index + 1} {class_name} ({object_kind})" }
            select {
                value: "{label.class_id}",
                disabled: lock_state == AccessMode::Locked,
                onclick: move |event| event.stop_propagation(),
                onchange: move |event| {
                    if let Ok(class_id) = event.value().parse::<u32>() {
                        onchange_class.call((label.index, class_id));
                    }
                },
                for (class_id, option_label) in class_options.iter().cloned() {
                    option {
                        value: "{class_id}",
                        "{option_label}"
                    }
                }
            }
            button {
                class: "delete",
                disabled: lock_state == AccessMode::Locked,
                onclick: move |event| {
                    event.stop_propagation();
                    ondelete.call(label.index);
                },
                "Delete"
            }
            if let Some(hint_text) = hint_text {
                div { class: "object-hint", "{hint_text}" }
            }
        }
    }
}

/// Review-hint marks (dashed box and badge) for red and yellow instances.
#[component]
fn HintLayer(
    boxes: Vec<(PixelBBox, bool)>,
    image_width: u32,
    image_height: u32,
) -> Element {
    rsx! {
        svg {
            style: "position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; overflow: visible;",
            "viewBox": "0 0 {image_width} {image_height}",
            "preserveAspectRatio": "xMinYMin meet",
            for (i, (bbox, red)) in boxes.into_iter().enumerate() {
                g { key: "{i}", class: if red { "hint red" } else { "hint yellow" },
                    rect {
                        class: "hint-box",
                        x: "{bbox.x}",
                        y: "{bbox.y}",
                        width: "{bbox.width}",
                        height: "{bbox.height}",
                    }
                    circle { class: "hint-badge", cx: "{bbox.x}", cy: "{bbox.y}", r: "9" }
                    text {
                        class: "hint-mark",
                        x: "{bbox.x}",
                        y: "{bbox.y}",
                        "text-anchor": "middle",
                        "dominant-baseline": "central",
                        if red { "!" } else { "?" }
                    }
                }
            }
        }
    }
}

/// Combined SVG overlay for edit mode (dblclick-to-select hit areas, vertex
/// handles of the selected polygon) and draw mode (click to place polygon
/// vertices, click first vertex to close).
#[component]
fn CanvasOverlay(
    labels: Vec<LabelObject>,
    image_width: u32,
    image_height: u32,
    interaction_mode: InteractionMode,
    drawing_vertices: Vec<Point>,
    /// Selected polygon: drag a handle to move a vertex, click an edge to
    /// insert one.
    edit_polygon: Option<LabelObject>,
    selected_vertex: Option<usize>,
    onselect: EventHandler<usize>,
    onaddvertex: EventHandler<Point>,
    onfinishdrawing: EventHandler<()>,
    onselectvertex: EventHandler<usize>,
    onmovevertex: EventHandler<(usize, Point)>,
    oninsertvertex: EventHandler<(usize, Point)>,
) -> Element {
    let mut cursor: Signal<Option<(f32, f32)>> = use_signal(|| None);
    // Vertex being dragged: (index, current position, moved yet). The move is
    // saved once, on release.
    let mut drag: Signal<Option<(usize, Point, bool)>> = use_signal(|| None);
    let mut finish_drag = move || {
        if let Some((vertex, point, true)) = drag() {
            onmovevertex.call((vertex, point));
        }
        drag.set(None);
    };
    let edit_points = edit_polygon
        .filter(|_| interaction_mode == InteractionMode::Edit)
        .map(|label| {
            let mut points = label.pixel_points;
            if let Some((vertex, point, true)) = drag()
                && let Some(dragged) = points.get_mut(vertex)
            {
                *dragged = point;
            }
            points
        });
    let edit_outline = edit_points.as_ref().map(|points| {
        points.iter().map(|p| format!("{},{}", p.x, p.y)).collect::<Vec<_>>().join(" ")
    });
    let edit_edges = edit_points
        .as_ref()
        .filter(|_| drag().is_none())
        .map(|points| {
            (0..points.len())
                .map(|i| (i, points[i], points[(i + 1) % points.len()]))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let is_draw = interaction_mode == InteractionMode::Draw;
    let n = drawing_vertices.len();
    let can_close = n >= 3;

    // Precompute strings & data needed inside RSX --------------------------
    let committed_pts: String = drawing_vertices
        .iter()
        .map(|p| format!("{},{}", p.x, p.y))
        .collect::<Vec<_>>()
        .join(" ");

    let cursor_val = cursor();
    let cursor_near_close = can_close
        && cursor_val.is_some_and(|(cx, cy)| {
            let f = &drawing_vertices[0];
            let dx = cx - f.x;
            let dy = cy - f.y;
            (dx * dx + dy * dy).sqrt() < CLOSE_ZONE_RADIUS * 2.0
        });

    // (index, x, y) for rendering vertex markers
    let vertex_items: Vec<(usize, f32, f32)> =
        drawing_vertices.iter().enumerate().map(|(i, v)| (i, v.x, v.y)).collect();

    // Preview line: last vertex → cursor
    let preview_line: Option<(f32, f32, f32, f32)> = cursor_val
        .and_then(|(cx, cy)| drawing_vertices.last().map(|l| (l.x, l.y, cx, cy)));

    // Extra closing-edge preview: cursor → vertex[0] (shown when near close zone)
    let close_preview: Option<(f32, f32, f32, f32)> = if cursor_near_close {
        let first = drawing_vertices.first().map(|v| (v.x, v.y));
        cursor_val.zip(first).map(|((cx, cy), (fx, fy))| (cx, cy, fx, fy))
    } else {
        None
    };

    // Clone vertices for use inside the onclick closure
    let dv_click = drawing_vertices.clone();

    rsx! {
        svg {
            style: "position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none;",
            "viewBox": "0 0 {image_width} {image_height}",
            "preserveAspectRatio": "xMinYMin meet",

            // ── Edit mode: transparent hit areas so dblclick selects labels ──
            if !is_draw {
                for label in labels.into_iter().filter(|l| l.visible) {
                    HitAreaShape { key: "{label.index}", label, onselect }
                }
            }

            // ── Edit mode: vertex editing of the selected polygon ──
            if let Some(outline) = edit_outline {
                polygon { class: "edit-outline", points: "{outline}", "pointer-events": "none" }
            }
            for (i, from, to) in edit_edges {
                line {
                    key: "edge-{i}",
                    class: "edge-hit",
                    "data-no-pan": "true",
                    "pointer-events": "stroke",
                    x1: "{from.x}", y1: "{from.y}", x2: "{to.x}", y2: "{to.y}",
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        let c = event.element_coordinates();
                        oninsertvertex.call((i + 1, Point::new(c.x as f32, c.y as f32)));
                    },
                }
            }
            for (i, point) in edit_points.iter().flatten().copied().enumerate() {
                circle {
                    key: "vertex-{i}",
                    class: if selected_vertex == Some(i) { "vertex-handle selected" } else { "vertex-handle" },
                    "data-no-pan": "true",
                    "pointer-events": "all",
                    cx: "{point.x}", cy: "{point.y}", r: "5",
                    onmousedown: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        onselectvertex.call(i);
                        drag.set(Some((i, point, false)));
                    },
                }
            }
            if drag().is_some() {
                // Captures the pointer while a vertex is dragged.
                rect {
                    x: "0",
                    y: "0",
                    width: "{image_width}",
                    height: "{image_height}",
                    fill: "transparent",
                    "data-no-pan": "true",
                    "pointer-events": "all",
                    style: "cursor: move;",
                    onmousemove: move |event: Event<MouseData>| {
                        let c = event.element_coordinates();
                        if let Some(dragged) = drag.write().as_mut() {
                            dragged.1 = Point::new(c.x as f32, c.y as f32);
                            dragged.2 = true;
                        }
                    },
                    onmouseup: move |_| finish_drag(),
                    onmouseleave: move |_| finish_drag(),
                }
            }

            // ── Draw mode ────────────────────────────────────────────────────
            if is_draw {
                // Full-canvas transparent rect to capture mouse events.
                rect {
                    x: "0",
                    y: "0",
                    width: "{image_width}",
                    height: "{image_height}",
                    fill: "transparent",
                    "pointer-events": "all",
                    style: "cursor: crosshair;",
                    onmousemove: move |event: Event<MouseData>| {
                        let c = event.element_coordinates();
                        cursor.set(Some((c.x as f32, c.y as f32)));
                    },
                    onmouseleave: move |_| cursor.set(None),
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        let c = event.element_coordinates();
                        let cx = c.x as f32;
                        let cy = c.y as f32;
                        // Close polygon if click lands near the first vertex.
                        if can_close {
                            let f = &dv_click[0];
                            let dx = cx - f.x;
                            let dy = cy - f.y;
                            if (dx * dx + dy * dy).sqrt() < CLOSE_ZONE_RADIUS * 2.0 {
                                onfinishdrawing.call(());
                                return;
                            }
                        }
                        onaddvertex.call(Point { x: cx, y: cy });
                    },
                }

                // Committed polygon fill + dashed border
                if n >= 2 {
                    polygon {
                        points: "{committed_pts}",
                        fill: "rgba(127,159,75,0.12)",
                        stroke: "#9fbe65",
                        "stroke-width": "1.5",
                        "stroke-dasharray": "8 4",
                        "pointer-events": "none",
                    }
                }

                // Preview line from last vertex to cursor
                if let Some((x1, y1, x2, y2)) = preview_line {
                    line {
                        x1: "{x1}", y1: "{y1}", x2: "{x2}", y2: "{y2}",
                        stroke: "#9fbe65",
                        "stroke-width": "1.5",
                        "stroke-dasharray": "5 3",
                        opacity: "0.7",
                        "pointer-events": "none",
                    }
                }

                // Closing-edge preview (cursor → vertex[0]) when hovering near close zone
                if let Some((x1, y1, x2, y2)) = close_preview {
                    line {
                        x1: "{x1}", y1: "{y1}", x2: "{x2}", y2: "{y2}",
                        stroke: "#c5e89e",
                        "stroke-width": "2",
                        "pointer-events": "none",
                    }
                }

                // Vertex markers
                for (i, vx, vy) in vertex_items {
                    if i == 0 && can_close {
                        // First vertex: close-zone indicator ring + dot
                        circle {
                            cx: "{vx}", cy: "{vy}",
                            r: "{CLOSE_ZONE_RADIUS}",
                            fill: if cursor_near_close { "rgba(127,159,75,0.35)" } else { "rgba(127,159,75,0.12)" },
                            stroke: "#9fbe65",
                            "stroke-width": "1.5",
                            "pointer-events": "none",
                        }
                        circle {
                            cx: "{vx}", cy: "{vy}",
                            r: "5",
                            fill: "#9fbe65",
                            stroke: "white",
                            "stroke-width": "1.5",
                            "pointer-events": "none",
                        }
                    } else {
                        circle {
                            cx: "{vx}", cy: "{vy}",
                            r: "5",
                            fill: "white",
                            stroke: "#9fbe65",
                            "stroke-width": "1.5",
                            "pointer-events": "none",
                        }
                    }
                }
            }
        }
    }
}

/// A single transparent hit-area shape (polygon or bbox rect) for one label.
#[component]
fn HitAreaShape(label: LabelObject, onselect: EventHandler<usize>) -> Element {
    let label_idx = label.index;
    match label.label_type {
        LabelType::Polygon => {
            let pts = label
                .pixel_points
                .iter()
                .map(|p| format!("{},{}", p.x, p.y))
                .collect::<Vec<_>>()
                .join(" ");
            rsx! {
                polygon {
                    points: "{pts}",
                    fill: "transparent",
                    stroke: "none",
                    "pointer-events": "all",
                    style: "cursor: pointer;",
                    ondoubleclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        onselect.call(label_idx);
                    },
                }
            }
        }
        LabelType::Bbox => {
            let bbox = label.pixel_bbox;
            rsx! {
                rect {
                    x: "{bbox.x}",
                    y: "{bbox.y}",
                    width: "{bbox.width}",
                    height: "{bbox.height}",
                    fill: "transparent",
                    stroke: "none",
                    "pointer-events": "all",
                    style: "cursor: pointer;",
                    ondoubleclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        onselect.call(label_idx);
                    },
                }
            }
        }
    }
}

fn reduce_state(mut app_state: Signal<AppState>, action: AppAction) -> Vec<AppEffect> {
    let mut state = app_state.write();
    match apply_action(&mut state, action) {
        Ok(result) => result.effects,
        Err(error) => {
            state.status.error_text = Some(error.to_string());
            Vec::new()
        }
    }
}

fn run_effects(api_base: String, app_state: Signal<AppState>, effects: Vec<AppEffect>) {
    for effect in effects {
        match effect {
            AppEffect::PersistLabels { image_path, labels, edit } => {
                let mut app_state = app_state;
                let api_base = api_base.clone();
                let request = SaveLabelsRequest {
                    labels,
                    edit,
                    visit_started: app_state.peek().visit_started,
                };
                spawn(async move {
                    match save_labels(
                        &api_base,
                        &image_path.to_string_lossy(),
                        &request,
                    )
                    .await
                    {
                        Ok(response) => {
                            {
                                let mut state = app_state.write();
                                state.status.status_text =
                                    Some(String::from("Labels saved"));
                                state.status.error_text = None;
                            }
                            let sidecar = response.sidecar.unwrap_or_default();
                            if let Some(warning) = sidecar.warning {
                                set_status_error(
                                    app_state,
                                    format!("Labels saved, but: {warning}"),
                                );
                            }
                            if let Some(status) = sidecar.status {
                                reduce_state(
                                    app_state,
                                    AppAction::ReviewStatusChanged {
                                        image_path: response.image_rel,
                                        status,
                                    },
                                );
                            }
                        }
                        Err(error) => set_status_error(app_state, error),
                    }
                });
            }
        }
    }
}

fn set_status_error(mut app_state: Signal<AppState>, message: String) {
    let mut state = app_state.write();
    state.status.error_text = Some(message);
}

fn sorted_class_ids(
    class_map: &HashMap<u32, String>,
    labels: &[LabelObject],
) -> Vec<u32> {
    let mut ids = class_map.keys().copied().collect::<BTreeSet<_>>();
    ids.extend(labels.iter().map(|label| label.class_id));
    ids.into_iter().collect()
}

fn render_overlay_data_uri(
    state: &AppState,
    color_map: &HashMap<u32, (u8, u8, u8)>,
    visible_labels: &[LabelObject],
) -> Option<String> {
    let dimensions = state.image_dimensions?;
    let svg = render_labels_to_svg(
        visible_labels,
        Some(color_map),
        Some(&state.class_map),
        &RenderOptions {
            show_bbox: state.show_bbox,
            show_segmask: state.show_segmask,
            show_class_id: state.show_class_id,
            show_class_name: state.show_class_name,
            selected_index: state.selected_object_index,
            image_width: dimensions.width,
        },
    );

    let wrapped = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMinYMin meet\">{svg}</svg>",
        dimensions.width, dimensions.height, dimensions.width, dimensions.height
    );

    Some(format!("data:image/svg+xml;utf8,{}", urlencoding::encode(&wrapped)))
}

fn build_image_url(api_base: &str, image_path: &str) -> String {
    build_endpoint(
        api_base,
        &format!("/api/image?image_path={}", urlencoding::encode(image_path)),
    )
}

fn build_endpoint(api_base: &str, path: &str) -> String {
    if api_base.is_empty() {
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(window) = web_sys::window()
                && let Ok(origin) = window.location().origin()
            {
                return format!("{origin}{path}");
            }
        }

        path.to_string()
    } else {
        format!("{api_base}{path}")
    }
}

async fn fetch_labels(
    api_base: &str,
    image_path: &str,
) -> Result<LabelsResponse, String> {
    let endpoint =
        format!("/api/labels?image_path={}", urlencoding::encode(image_path));
    fetch_json(api_base, &endpoint).await
}

async fn fetch_flat_index(api_base: &str) -> Result<Vec<FlatNode>, String> {
    Ok(fetch_json::<FlatIndexResponse>(api_base, "/api/tree/flat").await?.nodes)
}

async fn fetch_class_map(api_base: &str) -> Result<HashMap<u32, String>, String> {
    Ok(fetch_json::<ClassMapResponse>(api_base, "/api/class-map").await?.class_map)
}

async fn fetch_color_map(api_base: &str) -> Result<HashMap<u32, (u8, u8, u8)>, String> {
    Ok(fetch_json::<ColorMapResponse>(api_base, "/api/color-map")
        .await?
        .color_map
        .into_iter()
        .map(|(class_id, rgb)| (class_id, (rgb[0], rgb[1], rgb[2])))
        .collect())
}

/// Returns `None` when no review list is active.
async fn fetch_review(api_base: &str) -> Result<Option<ReviewInfo>, String> {
    let response = fetch_json::<ReviewResponse>(api_base, "/api/review").await?;
    if !response.enabled {
        return Ok(None);
    }
    Ok(Some(ReviewInfo {
        source: response.source.unwrap_or_else(|| String::from("review CSV")),
        image_count: response.entries.len(),
        first_image: response.entries.first().map(|entry| entry.image_path.clone()),
        issues: response
            .entries
            .into_iter()
            .map(|entry| (entry.image_path, entry.issues))
            .collect(),
        warning_count: response.warning_count,
        warnings: response.warnings,
    }))
}

/// Make the server show only the images listed in `csv`.
async fn upload_review_csv(
    api_base: &str,
    file_name: &str,
    csv: Vec<u8>,
) -> Result<(), String> {
    let endpoint = build_endpoint(
        api_base,
        &format!("/api/review?name={}", urlencoding::encode(file_name)),
    );
    let response = reqwest::Client::new()
        .put(endpoint)
        .header("content-type", "text/csv")
        .body(csv)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(error_text(response).await)
    }
}

/// Drop the active review list so the server shows the full dataset again.
async fn clear_review(api_base: &str) -> Result<(), String> {
    let response = reqwest::Client::new()
        .delete(build_endpoint(api_base, "/api/review"))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(error_text(response).await)
    }
}

/// Reload everything that depends on which images the server shows: the
/// tree, the review list and the class index. Also (re)selects an image, so
/// its labels are read again from the file the new view uses.
async fn refresh_dataset_view(api_base: &str, signals: DatasetSignals) {
    let DatasetSignals {
        app_state,
        mut flat_nodes,
        mut expanded_dirs,
        mut review,
        mut selected_image_path,
        mut tree_loading,
    } = signals;
    tree_loading.set(true);

    match fetch_flat_index(api_base).await {
        Ok(nodes) => flat_nodes.set(nodes),
        Err(error) => set_status_error(app_state, error),
    }
    let review_info = fetch_review(api_base).await.unwrap_or_else(|error| {
        set_status_error(app_state, error);
        None
    });

    let selected = selected_image_path.peek().clone();
    let next_selection = match &review_info {
        Some(info)
            if !selected
                .as_ref()
                .is_some_and(|path| info.issues.contains_key(path)) =>
        {
            info.first_image.clone()
        }
        _ => selected,
    };
    // Node ids change with the tree. A review list is small and targeted, so
    // show it fully expanded; otherwise open just the selected image's folders.
    let expanded = match &review_info {
        Some(_) => folder_ids(&flat_nodes.peek()),
        None => ancestor_folder_ids(&flat_nodes.peek(), next_selection.as_deref()),
    };
    expanded_dirs.set(expanded);
    review.set(review_info);
    if next_selection.is_some() {
        selected_image_path.set(next_selection);
    }

    match fetch_class_index(api_base).await {
        Ok(entries) => {
            let effects = reduce_state(app_state, AppAction::ClassIndexLoaded(entries));
            run_effects(api_base.to_owned(), app_state, effects);
        }
        Err(error) => set_status_error(app_state, error),
    }
    match fetch_json::<ReviewStatusResponse>(api_base, "/api/review-status").await {
        Ok(response) => {
            reduce_state(app_state, AppAction::ReviewStatusesLoaded(response.statuses));
        }
        Err(error) => set_status_error(app_state, error),
    }
    tree_loading.set(false);
}

fn folder_ids(nodes: &[FlatNode]) -> BTreeSet<u32> {
    nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Folder)
        .map(|node| node.id)
        .collect()
}

/// Ids of the folders containing `path`, so that it is visible in the tree.
/// Relies on `FlatNode::id` being the node's position in `nodes`.
fn ancestor_folder_ids(nodes: &[FlatNode], path: Option<&str>) -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    let mut current = path.and_then(|path| nodes.iter().find(|node| node.path == path));
    while let Some(parent) =
        current.and_then(|node| node.parent_id).and_then(|id| nodes.get(id as usize))
    {
        ids.insert(parent.id);
        current = Some(parent);
    }
    ids
}

/// The `message` of a JSON error response, or the raw body / status.
async fn error_text(response: reqwest::Response) -> String {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    match serde_json::from_str::<ErrorResponse>(&body) {
        Ok(error) if !error.message.is_empty() => error.message,
        _ if body.is_empty() => status.to_string(),
        _ => body,
    }
}

async fn fetch_class_index(
    api_base: &str,
) -> Result<HashMap<String, Vec<u32>>, String> {
    Ok(fetch_json::<ClassIndexResponse>(api_base, "/api/class-index").await?.entries)
}

async fn refresh_index(api_base: &str) -> Result<(), String> {
    let response = reqwest::Client::new()
        .post(build_endpoint(api_base, "/api/index/refresh"))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(response
            .text()
            .await
            .unwrap_or_else(|_| String::from("index refresh failed")))
    }
}

async fn save_labels(
    api_base: &str,
    image_path: &str,
    request: &SaveLabelsRequest,
) -> Result<LabelsResponse, String> {
    let client = reqwest::Client::new();
    let endpoint = build_endpoint(
        api_base,
        &format!("/api/labels?image_path={}", urlencoding::encode(image_path)),
    );
    let response = client
        .put(endpoint)
        .json(request)
        .send()
        .await
        .map_err(|error| error.to_string())?;

    if !response.status().is_success() {
        return Err(error_text(response).await);
    }
    response.json().await.map_err(|error| error.to_string())
}

async fn post_mark_reviewed(
    api_base: &str,
    image_path: &str,
    visit_started: u64,
) -> Result<MarkReviewedResponse, String> {
    let endpoint = build_endpoint(
        api_base,
        &format!(
            "/api/review-status/done?image_path={}",
            urlencoding::encode(image_path)
        ),
    );
    let response = reqwest::Client::new()
        .post(endpoint)
        .json(&MarkReviewedRequest { visit_started })
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(error_text(response).await);
    }
    response.json().await.map_err(|error| error.to_string())
}

async fn fetch_json<T>(api_base: &str, path: &str) -> Result<T, String>
where
    T: DeserializeOwned,
{
    let endpoint = build_endpoint(api_base, path);
    let response = reqwest::get(endpoint).await.map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(error_text(response).await);
    }

    response.json::<T>().await.map_err(|error| error.to_string())
}

#[component]
fn LockIcon(locked: bool) -> Element {
    rsx! {
        svg {
            "viewBox": "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "2",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            rect { x: "5", y: "11", width: "14", height: "10", rx: "2" }
            if locked {
                path { d: "M8 11V7a4 4 0 0 1 8 0v4" }
            } else {
                path { d: "M8 11V7a4 4 0 0 1 7.75-1.4" }
            }
        }
    }
}

#[component]
fn TreeNodeIcon(icon: NodeIcon) -> Element {
    match icon {
        NodeIcon::Folder => rsx! {
            svg {
                class: "tree-icon",
                "viewBox": "0 0 24 24",
                fill: "none",
                stroke: "currentColor",
                stroke_width: "1.8",
                stroke_linecap: "round",
                stroke_linejoin: "round",
                path { d: "M3 7.5a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" }
            }
        },
        NodeIcon::Image => rsx! {
            svg {
                class: "tree-icon",
                "viewBox": "0 0 24 24",
                fill: "none",
                stroke: "currentColor",
                stroke_width: "1.8",
                stroke_linecap: "round",
                stroke_linejoin: "round",
                rect { x: "4", y: "5", width: "16", height: "14", rx: "2" }
                circle { cx: "9", cy: "10", r: "1.5" }
                path { d: "m20 16-4.5-4.5L8 19" }
            }
        },
        NodeIcon::Placeholder => rsx! {
            svg {
                class: "tree-icon",
                "viewBox": "0 0 24 24",
                fill: "currentColor",
                circle { cx: "6", cy: "12", r: "1.3" }
                circle { cx: "12", cy: "12", r: "1.3" }
                circle { cx: "18", cy: "12", r: "1.3" }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use yoda_app::{AppState, StatusFilter};
    use yoda_data::{FilterMode, FlatNode, NodeKind};

    use super::{
        ImageStop, ancestor_folder_ids, build_children_map, compute_filtered_rows,
        folder_ids, image_order, neighbor_image,
    };

    fn node(id: u32, parent_id: Option<u32>, path: &str, kind: NodeKind) -> FlatNode {
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        FlatNode { id, parent_id, name, kind, path: path.to_owned() }
    }

    /// a/ (x: class 1, sub/ (y: class 2)), b/ (z: class 2)
    fn sample() -> (Vec<FlatNode>, HashMap<String, Vec<u32>>) {
        let nodes = vec![
            node(0, None, "a", NodeKind::Folder),
            node(1, Some(0), "a/sub", NodeKind::Folder),
            node(2, Some(1), "a/sub/y.jpg", NodeKind::Image),
            node(3, Some(0), "a/x.jpg", NodeKind::Image),
            node(4, None, "b", NodeKind::Folder),
            node(5, Some(4), "b/z.jpg", NodeKind::Image),
        ];
        let class_index = HashMap::from([
            (String::from("a/x.jpg"), vec![1]),
            (String::from("a/sub/y.jpg"), vec![2]),
            (String::from("b/z.jpg"), vec![2]),
        ]);
        (nodes, class_index)
    }

    fn filtered(
        class_index: HashMap<String, Vec<u32>>,
        filter: &[u32],
        mode: FilterMode,
    ) -> AppState {
        AppState {
            class_index,
            filter_classes: filter.iter().copied().collect(),
            filter_mode: mode,
            ..AppState::default()
        }
    }

    fn rows(
        filter: &[u32],
        mode: FilterMode,
        expanded: &[u32],
    ) -> Vec<(String, usize)> {
        let (nodes, class_index) = sample();
        let children = build_children_map(&nodes);
        compute_filtered_rows(
            &nodes,
            &children,
            &filtered(class_index, filter, mode),
            &expanded.iter().copied().collect::<BTreeSet<_>>(),
        )
        .into_iter()
        .map(|row| (row.path, row.depth))
        .collect()
    }

    fn expect(rows: &[(&str, usize)]) -> Vec<(String, usize)> {
        rows.iter().map(|&(path, depth)| (path.to_owned(), depth)).collect()
    }

    #[test]
    fn filtered_tree_hides_folders_without_matches_and_respects_expansion() {
        assert_eq!(
            rows(&[1], FilterMode::Any, &[0, 1, 4]),
            expect(&[("a", 0), ("a/x.jpg", 1)])
        );
        assert_eq!(
            rows(&[2], FilterMode::Any, &[0, 1, 4]),
            expect(&[
                ("a", 0),
                ("a/sub", 1),
                ("a/sub/y.jpg", 2),
                ("b", 0),
                ("b/z.jpg", 1)
            ])
        );
        // Collapsed folders are listed, their contents are not.
        assert_eq!(rows(&[2], FilterMode::Any, &[]), expect(&[("a", 0), ("b", 0)]));
    }

    #[test]
    fn filtered_tree_any_vs_all() {
        assert_eq!(rows(&[1, 2], FilterMode::Any, &[0, 1, 4]).len(), 6);
        assert!(rows(&[1, 2], FilterMode::All, &[0, 1, 4]).is_empty());
    }

    #[test]
    fn tree_expansion_after_switching_views() {
        let (nodes, _) = sample();
        assert_eq!(folder_ids(&nodes), BTreeSet::from([0, 1, 4]));
        assert_eq!(
            ancestor_folder_ids(&nodes, Some("a/sub/y.jpg")),
            BTreeSet::from([0, 1])
        );
        assert_eq!(ancestor_folder_ids(&nodes, Some("b/z.jpg")), BTreeSet::from([4]));
        assert!(ancestor_folder_ids(&nodes, Some("gone.jpg")).is_empty());
        assert!(ancestor_folder_ids(&nodes, None).is_empty());
    }

    #[test]
    fn image_order_follows_the_tree_and_marks_filtered_images() {
        let (nodes, class_index) = sample();
        let children = build_children_map(&nodes);
        let order = image_order(
            &nodes,
            &children,
            &filtered(class_index, &[2], FilterMode::Any),
        );
        let listed: Vec<(&str, bool)> = order
            .iter()
            .map(|stop| (stop.path.as_str(), stop.matches_filter))
            .collect();
        assert_eq!(
            listed,
            [("a/sub/y.jpg", true), ("a/x.jpg", false), ("b/z.jpg", true)]
        );
    }

    #[test]
    fn status_filter_hides_images_in_tree_and_navigation() {
        let (nodes, class_index) = sample();
        let children = build_children_map(&nodes);
        let state = AppState {
            review_statuses: Some(HashMap::from([
                (String::from("a/x.jpg"), String::from("done")),
                (String::from("b/z.jpg"), String::from("todo")),
            ])),
            status_filter: StatusFilter::Todo,
            ..filtered(class_index, &[], FilterMode::Any)
        };
        let rows: Vec<String> = compute_filtered_rows(
            &nodes,
            &children,
            &state,
            &BTreeSet::from([0, 1, 4]),
        )
        .into_iter()
        .map(|row| row.path)
        .collect();
        assert_eq!(rows, ["b", "b/z.jpg"]);
        let order = image_order(&nodes, &children, &state);
        assert_eq!(neighbor_image(&order, Some("a/x.jpg"), true), Some("b/z.jpg"));
        assert_eq!(neighbor_image(&order, Some("b/z.jpg"), false), None);
    }

    #[test]
    fn neighbor_image_skips_filtered_images_and_stops_at_the_ends() {
        let stop = |path: &str, matches_filter| ImageStop {
            path: path.into(),
            matches_filter,
        };
        let order = [stop("a", true), stop("b", false), stop("c", true)];

        assert_eq!(neighbor_image(&order, Some("a"), true), Some("c"));
        assert_eq!(neighbor_image(&order, Some("c"), false), Some("a"));
        assert_eq!(neighbor_image(&order, Some("c"), true), None);
        assert_eq!(neighbor_image(&order, Some("a"), false), None);
        // From an image the filter hides, move on from its position.
        assert_eq!(neighbor_image(&order, Some("b"), true), Some("c"));
        assert_eq!(neighbor_image(&order, Some("b"), false), Some("a"));
        // Nothing selected (or unknown image): start at either end.
        assert_eq!(neighbor_image(&order, None, true), Some("a"));
        assert_eq!(neighbor_image(&order, Some("zzz"), false), Some("c"));
        assert_eq!(neighbor_image(&[], None, true), None);
    }
}
