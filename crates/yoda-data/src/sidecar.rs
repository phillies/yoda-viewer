//! `<label>.meta.json` sidecars (schema version 1): where a label came from,
//! its review state, a changelog of every change, and review hints for
//! autolabeled instances.
//!
//! YoDa only changes the `review` block and appends to (or updates its own
//! last entry of) the `changelog`. Everything else is written back as read.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use yoda_core::write_atomic;

/// Highest sidecar schema version YoDa reads and writes.
pub const SIDECAR_SCHEMA_VERSION: u64 = 1;

/// The sidecar of a label file: `frame.txt` → `frame.meta.json`.
pub fn sidecar_path(label_path: &Path) -> PathBuf {
    label_path.with_extension("meta.json")
}

/// Kind of label edit, counted per image visit in the changelog's `ops`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelEdit {
    Added,
    Deleted,
    ClassChanged,
    GeometryChanged,
    Undone,
}

impl LabelEdit {
    fn key(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Deleted => "deleted",
            Self::ClassChanged => "class_changed",
            Self::GeometryChanged => "geometry_changed",
            Self::Undone => "undone",
        }
    }
}

/// Review hint for one autolabeled instance (`autolabel.instances[]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceHint {
    /// `[x_min, y_min, x_max, y_max]`, normalized to 0–1.
    pub bbox: [f32; 4],
    /// `green`, `yellow` or `red`.
    pub bucket: String,
    #[serde(default)]
    pub p_correct: Option<f32>,
    #[serde(default)]
    pub reasons: Vec<String>,
    #[serde(default)]
    pub alt_class: Option<String>,
}

/// What the UI needs from the sidecar of the open image.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SidecarSummary {
    /// `review.status`; `None` without a (usable) sidecar.
    pub status: Option<String>,
    pub hints: Vec<InstanceHint>,
    /// Why the sidecar is ignored, or why updating it failed.
    pub warning: Option<String>,
}

#[derive(Debug, Error)]
pub enum SidecarError {
    #[error("sidecar {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("sidecar {} was left unchanged: {reason}", path.display())]
    Unsupported { path: PathBuf, reason: String },
}

/// Who and when, for the changelog entries YoDa writes.
#[derive(Debug, Clone, Copy)]
pub struct Stamp<'a> {
    /// Unix seconds.
    pub now: u64,
    /// `YODA_REVIEWER`, written as `user`.
    pub reviewer: Option<&'a str>,
}

/// Read the sidecar of a label file; `Ok(None)` if there is none. A sidecar
/// YoDa cannot handle (not a JSON object, a newer schema, a `changelog` that
/// is not a list) is an error, so that it is never overwritten.
pub fn read_sidecar(label_path: &Path) -> Result<Option<Value>, SidecarError> {
    let path = sidecar_path(label_path);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(SidecarError::Io { path, source }),
    };
    let unsupported =
        |reason: String| SidecarError::Unsupported { path: path.clone(), reason };
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| unsupported(format!("invalid JSON ({error})")))?;
    if !value.is_object() {
        return Err(unsupported(String::from("not a JSON object")));
    }
    if let Some(version) = value.get("schema_version")
        && version.as_u64().is_none_or(|version| version > SIDECAR_SCHEMA_VERSION)
    {
        return Err(unsupported(format!("unsupported schema_version {version}")));
    }
    if value.get("changelog").is_some_and(|changelog| !changelog.is_array()) {
        return Err(unsupported(String::from("changelog is not a list")));
    }
    if value.get("review").is_some_and(|review| !review.is_object()) {
        return Err(unsupported(String::from("review is not an object")));
    }
    Ok(Some(value))
}

/// The sidecar as the UI shows it; a sidecar YoDa cannot use becomes a warning.
pub fn sidecar_summary(label_path: &Path) -> SidecarSummary {
    match read_sidecar(label_path) {
        Ok(None) => SidecarSummary::default(),
        Ok(Some(sidecar)) => SidecarSummary {
            status: status_of(&sidecar),
            hints: sidecar
                .pointer("/autolabel/instances")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|instance| InstanceHint::deserialize(instance).ok())
                .collect(),
            warning: None,
        },
        Err(error) => {
            SidecarSummary { warning: Some(error.to_string()), ..Default::default() }
        }
    }
}

/// `review.status` of a label's sidecar; `None` if missing or unusable.
pub fn review_status(label_path: &Path) -> Option<String> {
    read_sidecar(label_path).ok().flatten().and_then(|sidecar| status_of(&sidecar))
}

/// Record a label save in the sidecar, creating it if missing. Call after the
/// label file was written; `label_existed` tells whether it existed before.
/// Saves of one image visit share one `edited` entry. Returns the review status.
pub fn record_edit(
    label_path: &Path,
    image_rel: &str,
    label_existed: bool,
    visit_started: u64,
    edit: LabelEdit,
    stamp: Stamp<'_>,
) -> Result<String, SidecarError> {
    let mut sidecar = open_for_update(label_path, image_rel, label_existed)?;
    let visit = rfc3339(visit_started);
    let changelog = changelog_mut(&mut sidecar);
    let same_visit = changelog.last().is_some_and(|last| {
        last["actor"] == "yoda"
            && last["action"] == "edited"
            && last["visit_started_at"] == visit.as_str()
            && last["ops"].is_object()
    });
    if !same_visit {
        push_entry(
            changelog,
            json!({
                "at": "",
                "actor": "yoda",
                "action": "edited",
                "visit_started_at": visit,
                "label_sha256": "",
                "ops": {"added": 0, "deleted": 0, "class_changed": 0, "geometry_changed": 0, "undone": 0},
            }),
            stamp.reviewer,
        );
    }
    if let Some(entry) = changelog.last_mut() {
        entry["at"] = rfc3339(stamp.now).into();
        entry["label_sha256"] = label_sha256(label_path).into();
        let counter = &mut entry["ops"][edit.key()];
        *counter = (counter.as_u64().unwrap_or(0) + 1).into();
    }
    write_sidecar(label_path, &sidecar)?;
    Ok(status_of(&sidecar).unwrap_or_default())
}

/// Mark an image reviewed: set `review` to `done` and append a `reviewed`
/// entry. Returns the seconds spent on this visit.
pub fn record_review(
    label_path: &Path,
    image_rel: &str,
    visit_started: u64,
    stamp: Stamp<'_>,
) -> Result<u64, SidecarError> {
    let mut sidecar = open_for_update(label_path, image_rel, label_path.exists())?;
    let seconds_spent = stamp.now.saturating_sub(visit_started);
    let at = rfc3339(stamp.now);
    let review = &mut sidecar["review"];
    review["status"] = "done".into();
    review["reviewed_at"] = at.as_str().into();
    review["seconds_spent"] = seconds_spent.into();
    push_entry(
        changelog_mut(&mut sidecar),
        json!({
            "at": at,
            "actor": "yoda",
            "action": "reviewed",
            "label_sha256": label_sha256(label_path),
            "seconds_spent": seconds_spent,
        }),
        stamp.reviewer,
    );
    write_sidecar(label_path, &sidecar)?;
    Ok(seconds_spent)
}

/// UTC, RFC 3339, second precision: `2026-12-05T09:31:10Z`.
pub fn rfc3339(unix_seconds: u64) -> String {
    i64::try_from(unix_seconds)
        .ok()
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn status_of(sidecar: &Value) -> Option<String> {
    sidecar.pointer("/review/status")?.as_str().map(str::to_owned)
}

fn open_for_update(
    label_path: &Path,
    image_rel: &str,
    label_existed: bool,
) -> Result<Value, SidecarError> {
    Ok(read_sidecar(label_path)?.unwrap_or_else(|| {
        json!({
            "schema_version": SIDECAR_SCHEMA_VERSION,
            "image": image_rel,
            "source": {"type": if label_existed { "unknown" } else { "manual" }},
            "review": {"status": "todo", "reviewed_at": null, "seconds_spent": null},
            "changelog": [],
        })
    }))
}

fn changelog_mut(sidecar: &mut Value) -> &mut Vec<Value> {
    let changelog = &mut sidecar["changelog"];
    if !changelog.is_array() {
        *changelog = Value::Array(Vec::new());
    }
    match changelog {
        Value::Array(entries) => entries,
        _ => unreachable!("changelog was just made a list"),
    }
}

fn push_entry(changelog: &mut Vec<Value>, mut entry: Value, reviewer: Option<&str>) {
    if let (Some(user), Value::Object(fields)) = (reviewer, &mut entry) {
        fields.insert(String::from("user"), user.into());
    }
    changelog.push(entry);
}

/// Lowercase hex SHA-256 of the label file (of no bytes if it is missing).
fn label_sha256(label_path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(label_path).unwrap_or_default()))
}

fn write_sidecar(label_path: &Path, sidecar: &Value) -> Result<(), SidecarError> {
    let path = sidecar_path(label_path);
    let mut text = serde_json::to_vec_pretty(sidecar).map_err(io::Error::from);
    if let Ok(text) = &mut text {
        text.push(b'\n');
    }
    text.and_then(|text| write_atomic(&path, &text))
        .map_err(|source| SidecarError::Io { path, source })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::{
        LabelEdit, Stamp, read_sidecar, record_edit, record_review, review_status,
        rfc3339, sidecar_path, sidecar_summary,
    };

    const T0: u64 = 1_764_927_041; // 2025-12-05T09:30:41Z

    fn stamp(now: u64) -> Stamp<'static> {
        Stamp { now, reviewer: None }
    }

    fn label(temp: &TempDir) -> PathBuf {
        let path = temp.path().join("P17/frame_000123.txt");
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, "20 0.1 0.2 0.3 0.2 0.3 0.4\n").expect("write label");
        path
    }

    fn read(path: &Path) -> Value {
        read_sidecar(path).expect("read sidecar").expect("sidecar exists")
    }

    fn pipeline_sidecar() -> Value {
        json!({
            "schema_version": 1,
            "image": "P17/frame_000123.jpg",
            "source": {"type": "autolabel", "run_id": "r1", "extra": {"nested": [1, 2]}},
            "review": {"status": "todo", "reviewed_at": null, "seconds_spent": null},
            "changelog": [
                {"at": "2025-12-05T02:14:03Z", "actor": "autolabel", "action": "created", "label_sha256": "9f"}
            ],
            "autolabel": {
                "bucket": "yellow",
                "audit": false,
                "instances": [
                    {"bbox": [0.1, 0.2, 0.3, 0.4], "class_id": 20, "bucket": "red", "p_correct": 0.42,
                     "reasons": ["cls_margin_low", "small"], "alt_class": "uld", "future": {"k": 1}},
                    {"bbox": [0.5, 0.5, 0.6, 0.6], "bucket": "green", "p_correct": 0.99, "reasons": [], "alt_class": null}
                ]
            },
            "unknown_top_level": {"deep": {"deeper": true}}
        })
    }

    #[test]
    fn sidecar_sits_next_to_the_label() {
        assert_eq!(
            sidecar_path(Path::new("/data/labels/P17/TA_0712/frame_000123.txt")),
            Path::new("/data/labels/P17/TA_0712/frame_000123.meta.json")
        );
        assert_eq!(sidecar_path(Path::new("a/b.c.txt")), Path::new("a/b.c.meta.json"));
    }

    #[test]
    fn timestamps_are_utc_rfc3339_seconds() {
        assert_eq!(rfc3339(T0), "2025-12-05T09:30:41Z");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn edits_share_one_entry_per_visit() {
        let temp = TempDir::new().expect("tempdir");
        let label = label(&temp);
        let rel = "P17/frame_000123.jpg";

        record_edit(&label, rel, true, T0, LabelEdit::ClassChanged, stamp(T0 + 5))
            .expect("first save");
        record_edit(&label, rel, true, T0, LabelEdit::ClassChanged, stamp(T0 + 9))
            .expect("second save");
        fs::write(&label, "").expect("change label");
        record_edit(&label, rel, true, T0, LabelEdit::Deleted, stamp(T0 + 29))
            .expect("third save");
        let changelog = read(&label)["changelog"].clone();
        assert_eq!(changelog.as_array().expect("list").len(), 1);
        assert_eq!(
            changelog[0],
            json!({
                "at": "2025-12-05T09:31:10Z",
                "actor": "yoda",
                "action": "edited",
                "visit_started_at": "2025-12-05T09:30:41Z",
                // SHA-256 of the empty label file.
                "label_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "ops": {"added": 0, "deleted": 1, "class_changed": 2, "geometry_changed": 0, "undone": 0},
            })
        );

        // A new visit appends a new entry.
        record_edit(&label, rel, true, T0 + 60, LabelEdit::Added, stamp(T0 + 70))
            .expect("next visit");
        let changelog = read(&label)["changelog"].clone();
        assert_eq!(changelog.as_array().expect("list").len(), 2);
        assert_eq!(changelog[1]["ops"]["added"], 1);
        assert_eq!(changelog[1]["visit_started_at"], rfc3339(T0 + 60));
    }

    #[test]
    fn save_keeps_everything_but_review_and_changelog() {
        let temp = TempDir::new().expect("tempdir");
        let label = label(&temp);
        let original = pipeline_sidecar();
        fs::write(sidecar_path(&label), original.to_string()).expect("write sidecar");

        let status = record_edit(
            &label,
            "ignored.jpg",
            true,
            T0,
            LabelEdit::GeometryChanged,
            Stamp { now: T0, reviewer: Some("anna") },
        )
        .expect("save");
        assert_eq!(status, "todo");
        record_review(&label, "ignored.jpg", T0, stamp(T0 + 59)).expect("review");

        let mut saved = read(&label);
        let changelog = saved["changelog"].clone();
        assert_eq!(changelog[0], original["changelog"][0]);
        assert_eq!(changelog[1]["user"], "anna");
        assert_eq!(saved["review"]["status"], "done");
        let mut expected = original;
        for value in [&mut saved, &mut expected] {
            let fields = value.as_object_mut().expect("object");
            fields.remove("review");
            fields.remove("changelog");
        }
        assert_eq!(saved, expected);
    }

    #[test]
    fn missing_sidecar_is_created() {
        let temp = TempDir::new().expect("tempdir");
        let label = label(&temp);
        record_edit(&label, "P17/a.jpg", false, T0, LabelEdit::Added, stamp(T0))
            .expect("save new label");
        let created = read(&label);
        assert_eq!(created["schema_version"], 1);
        assert_eq!(created["image"], "P17/a.jpg");
        assert_eq!(created["source"], json!({"type": "manual"}));
        assert_eq!(
            created["review"],
            json!({"status": "todo", "reviewed_at": null, "seconds_spent": null})
        );
        assert_eq!(created["changelog"].as_array().expect("list").len(), 1);
        assert!(created["changelog"][0].get("user").is_none());

        fs::remove_file(sidecar_path(&label)).expect("remove");
        record_edit(&label, "P17/a.jpg", true, T0, LabelEdit::Deleted, stamp(T0))
            .expect("save existing label");
        assert_eq!(read(&label)["source"], json!({"type": "unknown"}));
    }

    #[test]
    fn unusable_sidecars_are_left_untouched() {
        let temp = TempDir::new().expect("tempdir");
        let label = label(&temp);
        for content in [
            String::from("{not json"),
            json!({"schema_version": 2, "changelog": []}).to_string(),
            json!({"schema_version": 1, "changelog": {}}).to_string(),
            String::from("[]"),
        ] {
            fs::write(sidecar_path(&label), &content).expect("write sidecar");
            assert!(
                record_edit(&label, "a.jpg", true, T0, LabelEdit::Added, stamp(T0))
                    .is_err()
            );
            assert!(record_review(&label, "a.jpg", T0, stamp(T0)).is_err());
            assert_eq!(
                fs::read_to_string(sidecar_path(&label)).expect("read"),
                content
            );
            let summary = sidecar_summary(&label);
            assert!(summary.warning.is_some(), "{content}");
            assert_eq!(summary.status, None);
        }
    }

    #[test]
    fn marking_reviewed_sets_review_and_appends_entry() {
        let temp = TempDir::new().expect("tempdir");
        let label = label(&temp);
        assert_eq!(review_status(&label), None);

        let seconds = record_review(&label, "a.jpg", T0, stamp(T0 + 59)).expect("mark");
        assert_eq!(seconds, 59);
        let sidecar = read(&label);
        assert_eq!(
            sidecar["review"],
            json!({"status": "done", "reviewed_at": "2025-12-05T09:31:40Z", "seconds_spent": 59})
        );
        let entry = &sidecar["changelog"][0];
        assert_eq!(entry["action"], "reviewed");
        assert_eq!(entry["seconds_spent"], 59);
        assert_eq!(entry["label_sha256"].as_str().map(str::len), Some(64));

        // Marking again appends another entry and updates the review block.
        record_review(&label, "a.jpg", T0 + 100, stamp(T0 + 110)).expect("mark again");
        let sidecar = read(&label);
        assert_eq!(sidecar["changelog"].as_array().expect("list").len(), 2);
        assert_eq!(sidecar["review"]["seconds_spent"], 10);
        assert_eq!(review_status(&label).as_deref(), Some("done"));
    }

    #[test]
    fn summary_reads_status_and_hints() {
        let temp = TempDir::new().expect("tempdir");
        let label = label(&temp);
        fs::write(sidecar_path(&label), pipeline_sidecar().to_string())
            .expect("write sidecar");
        let summary = sidecar_summary(&label);
        assert_eq!(summary.status.as_deref(), Some("todo"));
        assert_eq!(summary.hints.len(), 2);
        assert_eq!(summary.hints[0].bucket, "red");
        assert_eq!(summary.hints[0].reasons, ["cls_margin_low", "small"]);
        assert_eq!(summary.hints[0].alt_class.as_deref(), Some("uld"));
        assert_eq!(summary.hints[1].alt_class, None);
        assert_eq!(summary.warning, None);
    }
}
