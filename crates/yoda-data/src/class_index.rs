use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use yoda_core::LabelObject;

#[cfg(not(target_arch = "wasm32"))]
mod cache;

/// Controls how multiple selected classes are combined during filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FilterMode {
    /// Show images that contain at least one of the selected classes.
    #[default]
    Any,
    /// Show images that contain every one of the selected classes.
    All,
}

/// File name of the SQLite cache stored in the label root.
pub const INDEX_DB_FILE: &str = ".yoda_index.sqlite";

/// Outcome of an index refresh.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshStats {
    pub total: usize,
    pub rescanned: usize,
    pub removed: usize,
}

/// Dataset statistics: image counts overall and per class.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetStats {
    pub images: usize,
    pub unlabeled: usize,
    /// (class id, number of images containing that class), sorted by class id.
    pub images_per_class: Vec<(u32, usize)>,
}

/// Sparse map: dataset-relative image path → sorted list of class IDs
/// present in the corresponding label file.
///
/// Persisted to `<label_root>/.yoda_index.sqlite`, keyed by label file
/// mtime/size so that refreshes only re-read label files that changed.
/// The cache file is dot-prefixed and therefore excluded by `scan_dataset_tree`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClassIndex {
    /// Key: dataset-relative path (forward slashes, e.g. "train/car25.jpg")
    /// Value: sorted, deduplicated list of class IDs present in that image.
    pub entries: HashMap<String, Vec<u32>>,
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(skip)]
    db_path: Option<PathBuf>,
}

impl ClassIndex {
    /// Aggregate dataset statistics derived from the index.
    pub fn stats(&self) -> DatasetStats {
        let mut per_class: std::collections::BTreeMap<u32, usize> = Default::default();
        let mut unlabeled = 0;
        for classes in self.entries.values() {
            if classes.is_empty() {
                unlabeled += 1;
            }
            for id in classes {
                *per_class.entry(*id).or_default() += 1;
            }
        }
        DatasetStats {
            images: self.entries.len(),
            unlabeled,
            images_per_class: per_class.into_iter().collect(),
        }
    }

    /// Returns the union of all class IDs present anywhere in the dataset.
    pub fn all_class_ids(&self) -> BTreeSet<u32> {
        self.entries.values().flatten().copied().collect()
    }

    /// Returns dataset-relative paths of images that match the given filter.
    pub fn matching_images(
        &self,
        required: &BTreeSet<u32>,
        mode: FilterMode,
    ) -> HashSet<&str> {
        if required.is_empty() {
            return self.entries.keys().map(String::as_str).collect();
        }
        self.entries
            .iter()
            .filter(|(_, classes)| match mode {
                FilterMode::Any => classes.iter().any(|id| required.contains(id)),
                FilterMode::All => required.iter().all(|id| classes.contains(id)),
            })
            .map(|(path, _)| path.as_str())
            .collect()
    }
}

/// Extract all unique class IDs from a YOLO label file (best-effort; returns empty on error).
pub fn extract_class_ids_from_label_file(label_path: &Path) -> Vec<u32> {
    let Ok(content) = fs::read_to_string(label_path) else {
        return Vec::new();
    };
    let mut ids: BTreeSet<u32> = BTreeSet::new();
    for line in content.lines() {
        if let Some(first) = line.split_whitespace().next()
            && let Ok(id) = first.parse::<u32>()
        {
            ids.insert(id);
        }
    }
    ids.into_iter().collect()
}

/// Extract unique class IDs from an in-memory slice of label objects.
pub fn extract_class_ids(labels: &[LabelObject]) -> Vec<u32> {
    let ids: BTreeSet<u32> = labels.iter().map(|l| l.class_id).collect();
    ids.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan_dataset_tree;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().expect("tempdir");
        let images = temp.path().join("images");
        let labels = temp.path().join("labels");
        fs::create_dir_all(&images).expect("images dir");
        fs::create_dir_all(&labels).expect("labels dir");
        for name in ["a", "b"] {
            fs::write(images.join(format!("{name}.jpg")), b"x").expect("image");
        }
        fs::write(labels.join("a.txt"), "0 0.5 0.5 0.1 0.1\n2 0.5 0.5 0.1 0.1\n")
            .expect("label");
        (temp, images, labels)
    }

    #[test]
    fn builds_persists_and_reuses_cache() {
        let (_temp, images, labels) = setup();
        let flat = scan_dataset_tree(&images);
        let index = ClassIndex::load_or_build(&images, &labels, &flat);
        assert_eq!(index.entries.get("a.jpg"), Some(&vec![0, 2]));
        assert_eq!(index.entries.get("b.jpg"), Some(&Vec::new()));
        assert!(labels.join(INDEX_DB_FILE).exists());

        let mut again = ClassIndex::load_or_build(&images, &labels, &flat);
        let stats = again.refresh(&images, &labels, &flat);
        assert_eq!(stats.rescanned, 0);
        assert_eq!(again.entries, index.entries);
    }

    #[test]
    fn refresh_detects_external_edits_and_removals() {
        let (_temp, images, labels) = setup();
        let flat = scan_dataset_tree(&images);
        let mut index = ClassIndex::load_or_build(&images, &labels, &flat);

        fs::write(labels.join("b.txt"), "5 0.5 0.5 0.1 0.1\n").expect("label");
        let stats = index.refresh(&images, &labels, &flat);
        assert_eq!(stats.rescanned, 1);
        assert_eq!(index.entries.get("b.jpg"), Some(&vec![5]));

        fs::remove_file(images.join("a.jpg")).expect("remove");
        let flat = scan_dataset_tree(&images);
        let stats = index.refresh(&images, &labels, &flat);
        assert_eq!(stats.removed, 1);
        assert!(!index.entries.contains_key("a.jpg"));
    }

    #[test]
    fn stats_count_images_per_class() {
        let (_temp, images, labels) = setup();
        let flat = scan_dataset_tree(&images);
        let stats = ClassIndex::load_or_build(&images, &labels, &flat).stats();
        assert_eq!(stats.images, 2);
        assert_eq!(stats.unlabeled, 1);
        assert_eq!(stats.images_per_class, vec![(0, 1), (2, 1)]);
    }
}
