//! Review lists: a CSV that restricts the viewer to a subset of the dataset.
//!
//! Expected columns (header row required, extra columns are ignored):
//!
//! | column       | required | meaning                                          |
//! |--------------|----------|--------------------------------------------------|
//! | `image_path` | yes      | image path relative to the image root            |
//! | `label_path` | no       | label path relative to the label root            |
//! | `issue`      | no       | free-text description shown in the UI            |
//!
//! An image may appear on several rows; its issues are collected in order.
//! Paths may optionally start with the root folder's own name (e.g.
//! `images/train/a.jpg` with an image root of `/data/images`). Label paths
//! must point to `.txt` files, since saving writes YOLO labels there.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

use crate::{
    ClassIndex, FlatIndex, FlatNode, NodeKind, dataset_relative_path,
    extract_class_ids_from_label_file, map_image_to_label_path,
};

/// One image selected for review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewEntry {
    /// Dataset-relative image path with `/` separators — the same key used by
    /// [`FlatNode::path`] and the class index.
    pub image_path: String,
    /// Canonical absolute image path.
    pub image_abs: PathBuf,
    /// Absolute label path (the file may not exist yet).
    pub label_abs: PathBuf,
    /// Issue descriptions from every CSV row naming this image (empty ones skipped).
    pub issues: Vec<String>,
}

/// The parsed contents of a review CSV, in CSV order, one entry per image.
#[derive(Debug, Clone, Default)]
pub struct ReviewList {
    pub source: PathBuf,
    pub entries: Vec<ReviewEntry>,
    /// Human-readable notes about rows that were skipped or adjusted.
    pub warnings: Vec<String>,
}

#[derive(Debug, Error)]
pub enum ReviewError {
    #[error("read review CSV {path:?}: {source}")]
    Csv {
        path: PathBuf,
        #[source]
        source: csv::Error,
    },
    #[error("review CSV {path:?} has no `image_path` column (found: {found})")]
    MissingImageColumn { path: PathBuf, found: String },
    #[error("review CSV {path:?} contains no rows")]
    Empty { path: PathBuf },
    #[error(
        "none of the {rows} rows in review CSV {path:?} point to an image under {image_root:?}; first problem: {first_warning}"
    )]
    NoImages { path: PathBuf, rows: usize, image_root: PathBuf, first_warning: String },
}

impl ReviewList {
    /// Parse `csv_path` and resolve every row against the (canonical) roots.
    ///
    /// Rows whose image cannot be found, or whose paths try to leave their
    /// root, are skipped and reported in [`ReviewList::warnings`]. Loading
    /// fails only if the file is unreadable or no row resolves to an image.
    pub fn load(
        csv_path: &Path,
        image_root: &Path,
        label_root: &Path,
    ) -> Result<Self, ReviewError> {
        let file = fs::File::open(csv_path).map_err(|error| ReviewError::Csv {
            path: csv_path.to_path_buf(),
            source: error.into(),
        })?;
        Self::from_reader(csv_path, file, image_root, label_root)
    }

    /// Like [`ReviewList::load`], but reads the CSV from `reader` (e.g. an
    /// uploaded file). `csv_path` is only used for display and error messages.
    pub fn from_reader(
        csv_path: &Path,
        reader: impl Read,
        image_root: &Path,
        label_root: &Path,
    ) -> Result<Self, ReviewError> {
        let csv_error =
            |source| ReviewError::Csv { path: csv_path.to_path_buf(), source };
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .flexible(true)
            .from_reader(reader);

        let headers = reader.headers().map_err(csv_error)?.clone();
        let column = |name: &str| {
            headers.iter().position(|header| {
                header.trim_start_matches('\u{feff}').eq_ignore_ascii_case(name)
            })
        };
        let Some(image_col) = column("image_path") else {
            return Err(ReviewError::MissingImageColumn {
                path: csv_path.to_path_buf(),
                found: headers.iter().collect::<Vec<_>>().join(", "),
            });
        };
        let label_col = column("label_path");
        let issue_col = column("issue");

        let mut list = Self { source: csv_path.to_path_buf(), ..Self::default() };
        let mut by_image: HashMap<PathBuf, usize> = HashMap::new();
        let mut rows = 0;

        for record in reader.records() {
            let record = record.map_err(csv_error)?;
            let line = record.position().map_or(0, csv::Position::line);
            let field = |col: Option<usize>| {
                col.and_then(|col| record.get(col)).filter(|value| !value.is_empty())
            };
            let Some(raw_image) = field(Some(image_col)) else {
                if record.iter().any(|value| !value.is_empty()) {
                    list.warnings
                        .push(format!("line {line}: empty image_path, row skipped"));
                }
                continue;
            };
            rows += 1;

            let image_abs = match resolve_image(image_root, raw_image) {
                Ok(path) => path,
                Err(reason) => {
                    list.warnings.push(format!(
                        "line {line}: {raw_image:?} {reason}, row skipped"
                    ));
                    continue;
                }
            };
            let label_abs = match field(label_col) {
                Some(raw_label) => match resolve_label(label_root, raw_label) {
                    Ok(path) => path,
                    Err(reason) => {
                        list.warnings.push(format!(
                            "line {line}: label path {raw_label:?} {reason}, row skipped"
                        ));
                        continue;
                    }
                },
                None => {
                    match map_image_to_label_path(&image_abs, image_root, label_root) {
                        Ok(path) => path,
                        Err(error) => {
                            list.warnings
                                .push(format!("line {line}: {error}, row skipped"));
                            continue;
                        }
                    }
                }
            };
            let issue = field(issue_col).map(str::to_owned);

            if let Some(&index) = by_image.get(&image_abs) {
                let entry = &mut list.entries[index];
                if entry.label_abs != label_abs {
                    list.warnings.push(format!(
                        "line {line}: {raw_image:?} already listed with label {:?}; keeping the first label path",
                        entry.label_abs
                    ));
                }
                entry.issues.extend(issue);
                continue;
            }

            by_image.insert(image_abs.clone(), list.entries.len());
            list.entries.push(ReviewEntry {
                image_path: dataset_relative_path(image_root, &image_abs),
                image_abs,
                label_abs,
                issues: issue.into_iter().collect(),
            });
        }

        if rows == 0 {
            return Err(ReviewError::Empty { path: csv_path.to_path_buf() });
        }
        if list.entries.is_empty() {
            return Err(ReviewError::NoImages {
                path: csv_path.to_path_buf(),
                rows,
                image_root: image_root.to_path_buf(),
                first_warning: list.warnings.first().cloned().unwrap_or_default(),
            });
        }
        Ok(list)
    }

    /// Map of canonical image path → label path, for
    /// [`crate::LocalDatasetRepository::with_label_overrides`].
    pub fn label_overrides(&self) -> HashMap<PathBuf, PathBuf> {
        self.entries
            .iter()
            .map(|entry| (entry.image_abs.clone(), entry.label_abs.clone()))
            .collect()
    }

    /// Dataset-relative image path → issues, for every listed image.
    pub fn issues_by_image(&self) -> HashMap<&str, &[String]> {
        self.entries
            .iter()
            .map(|entry| (entry.image_path.as_str(), entry.issues.as_slice()))
            .collect()
    }

    /// Class index covering only the listed images, read from their label files.
    pub fn class_index(&self) -> ClassIndex {
        // In memory only: the SQLite cache tracks the mirrored label paths.
        let mut index = ClassIndex::default();
        index.entries = self
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.image_path.clone(),
                    extract_class_ids_from_label_file(&entry.label_abs),
                )
            })
            .collect();
        index
    }

    /// Tree containing only the listed images and their ancestor folders, in
    /// the same order as [`crate::scan_dataset_tree`] (folders first, then
    /// case-insensitive by name).
    pub fn flat_index(&self) -> FlatIndex {
        #[derive(Default)]
        struct Dir {
            dirs: BTreeMap<(String, String), Dir>,
            files: BTreeMap<(String, String), String>,
        }
        fn sort_key(name: &str) -> (String, String) {
            (name.to_lowercase(), name.to_owned())
        }
        fn emit(
            dir: &Dir,
            parent: Option<u32>,
            prefix: &str,
            nodes: &mut Vec<FlatNode>,
        ) {
            for ((_, name), child) in &dir.dirs {
                let id = nodes.len() as u32;
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                nodes.push(FlatNode {
                    id,
                    parent_id: parent,
                    name: name.clone(),
                    kind: NodeKind::Folder,
                    path: path.clone(),
                });
                emit(child, Some(id), &path, nodes);
            }
            for ((_, name), path) in &dir.files {
                nodes.push(FlatNode {
                    id: nodes.len() as u32,
                    parent_id: parent,
                    name: name.clone(),
                    kind: NodeKind::Image,
                    path: path.clone(),
                });
            }
        }

        let mut root = Dir::default();
        for entry in &self.entries {
            let mut parts: Vec<&str> = entry.image_path.split('/').collect();
            let Some(file_name) = parts.pop() else { continue };
            let dir = parts.into_iter().fold(&mut root, |dir, part| {
                dir.dirs.entry(sort_key(part)).or_default()
            });
            dir.files.insert(sort_key(file_name), entry.image_path.clone());
        }

        let mut nodes = Vec::new();
        emit(&root, None, "", &mut nodes);
        FlatIndex { nodes: nodes.into(), image_count: self.entries.len() }
    }
}

/// Resolve a CSV image path to a canonical file under `image_root`.
fn resolve_image(image_root: &Path, raw: &str) -> Result<PathBuf, &'static str> {
    let candidate =
        resolve_under_root(image_root, raw).ok_or("is not a plain relative path")?;
    let canonical = fs::canonicalize(&candidate).map_err(|_| "was not found")?;
    if !canonical.starts_with(image_root) {
        return Err("resolves outside the image root");
    }
    if !canonical.is_file() {
        return Err("is not a file");
    }
    Ok(canonical)
}

/// Resolve a CSV label path under `label_root`. Only `.txt` files are
/// accepted, so a review list can never direct label saves at other files.
fn resolve_label(label_root: &Path, raw: &str) -> Result<PathBuf, &'static str> {
    let path =
        resolve_under_root(label_root, raw).ok_or("is not a plain relative path")?;
    let is_txt =
        path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("txt"));
    if !is_txt {
        return Err("is not a .txt file");
    }
    Ok(path)
}

/// Join a relative CSV path onto `root`, rejecting absolute paths and `..`.
///
/// If the literal join does not exist and the path starts with the root's own
/// folder name (`images/...` under `/data/images`), that component is dropped.
fn resolve_under_root(root: &Path, raw: &str) -> Option<PathBuf> {
    let relative = Path::new(raw);
    if !relative.components().all(|component| matches!(component, Component::Normal(_)))
    {
        return None;
    }

    let literal = root.join(relative);
    if literal.exists() {
        return Some(literal);
    }
    root.file_name()
        .and_then(|root_name| relative.strip_prefix(root_name).ok())
        .filter(|stripped| !stripped.as_os_str().is_empty())
        .map(|stripped| root.join(stripped))
        .or(Some(literal))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    use super::{ReviewError, ReviewList};
    use crate::NodeKind;

    struct Dataset {
        _temp: TempDir,
        images: PathBuf,
        labels: PathBuf,
        csv: PathBuf,
    }

    fn dataset(files: &[&str], csv: &str) -> Dataset {
        let temp = TempDir::new().expect("tempdir");
        let root = fs::canonicalize(temp.path()).expect("canonical tempdir");
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(
                &path,
                if file.ends_with(".txt") { "3 0.5 0.5 0.1 0.1\n" } else { "" },
            )
            .expect("write");
        }
        fs::create_dir_all(root.join("images")).expect("mkdir images");
        fs::create_dir_all(root.join("labels")).expect("mkdir labels");
        let csv_path = root.join("review.csv");
        fs::write(&csv_path, csv).expect("write csv");
        Dataset {
            images: root.join("images"),
            labels: root.join("labels"),
            csv: csv_path,
            _temp: temp,
        }
    }

    fn load(data: &Dataset) -> Result<ReviewList, ReviewError> {
        ReviewList::load(&data.csv, &data.images, &data.labels)
    }

    #[test]
    fn resolves_paths_with_and_without_root_prefix() {
        let data = dataset(
            &["images/A/x.jpg", "images/B/y.jpg", "labels/A/x.txt", "labels/B/y.txt"],
            "image_path,label_path,issue\n\
             images/A/x.jpg,labels/A/x.txt,\"[high] arm: degenerate polygon (fill 0.001, area 42 px2)\"\n\
             B/y.jpg,B/y.txt,minor\n",
        );
        let list = load(&data).expect("load review list");
        assert!(list.warnings.is_empty(), "{:?}", list.warnings);
        assert_eq!(list.entries.len(), 2);
        assert_eq!(list.entries[0].image_path, "A/x.jpg");
        assert_eq!(list.entries[0].image_abs, data.images.join("A/x.jpg"));
        assert_eq!(list.entries[0].label_abs, data.labels.join("A/x.txt"));
        assert_eq!(
            list.entries[0].issues,
            ["[high] arm: degenerate polygon (fill 0.001, area 42 px2)"]
        );
        assert_eq!(list.entries[1].image_path, "B/y.jpg");
        assert_eq!(list.entries[1].label_abs, data.labels.join("B/y.txt"));
    }

    #[test]
    fn groups_issues_per_image_and_skips_bad_rows() {
        let data = dataset(
            &["images/A/x.jpg", "outside.jpg"],
            "\u{feff}Image_Path,issue,extra\n\
             A/x.jpg,first,1\n\
             A/missing.jpg,gone,2\n\
             A/x.jpg,second,3\n\
             ../outside.jpg,escape,4\n\
             /etc/passwd,absolute,5\n\
             A/x.jpg,,6\n\
             ,,\n",
        );
        let list = load(&data).expect("load review list");
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].issues, ["first", "second"]);
        // No label_path column: falls back to the mirrored label location.
        assert_eq!(list.entries[0].label_abs, data.labels.join("A/x.txt"));
        assert_eq!(list.warnings.len(), 3, "{:?}", list.warnings);
        assert!(list.warnings[0].contains("line 3"), "{:?}", list.warnings);
    }

    #[test]
    fn rejects_label_paths_that_escape_the_label_root() {
        let data =
            dataset(&["images/x.jpg"], "image_path,label_path\nx.jpg,../../evil.txt\n");
        let error = load(&data).expect_err("no usable rows");
        assert!(matches!(error, ReviewError::NoImages { rows: 1, .. }), "{error}");
        assert!(error.to_string().contains("not a plain relative path"), "{error}");
    }

    #[test]
    fn rejects_label_paths_that_are_not_txt_files() {
        let data = dataset(
            &["images/x.jpg", "images/y.jpg"],
            "image_path,label_path\nx.jpg,classes.yaml\ny.jpg,y.TXT\n",
        );
        let list = load(&data).expect("load review list");
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].label_abs, data.labels.join("y.TXT"));
        assert!(list.warnings[0].contains("not a .txt file"), "{:?}", list.warnings);
    }

    #[test]
    fn parses_uploaded_bytes() {
        let data = dataset(&["images/A/x.jpg"], "unused");
        let csv = "image_path,issue\nimages/A/x.jpg,from upload\n";
        let list = ReviewList::from_reader(
            Path::new("upload.csv"),
            csv.as_bytes(),
            &data.images,
            &data.labels,
        )
        .expect("parse uploaded CSV");
        assert_eq!(list.source, Path::new("upload.csv"));
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].issues, ["from upload"]);
    }

    #[test]
    fn reports_missing_column_and_empty_files() {
        let data = dataset(&[], "path,issue\na.jpg,x\n");
        assert!(matches!(load(&data), Err(ReviewError::MissingImageColumn { .. })));

        let data = dataset(&[], "image_path,label_path,issue\n");
        assert!(matches!(load(&data), Err(ReviewError::Empty { .. })));

        let missing =
            ReviewList::load(Path::new("/nope/x.csv"), Path::new("/"), Path::new("/"));
        assert!(matches!(missing, Err(ReviewError::Csv { .. })));
    }

    #[test]
    fn flat_index_contains_only_listed_images_folders_first() {
        let data = dataset(
            &[
                "images/b.jpg",
                "images/Z/c.jpg",
                "images/a/d/e.jpg",
                "images/a/f.jpg",
                "images/a/unlisted.jpg",
            ],
            "image_path\nb.jpg\nZ/c.jpg\na/f.jpg\na/d/e.jpg\n",
        );
        let index = load(&data).expect("load").flat_index();
        let rendered: Vec<(Option<u32>, &str, NodeKind)> = index
            .nodes
            .iter()
            .map(|n| (n.parent_id, n.path.as_str(), n.kind))
            .collect();
        assert_eq!(
            rendered,
            vec![
                (None, "a", NodeKind::Folder),
                (Some(0), "a/d", NodeKind::Folder),
                (Some(1), "a/d/e.jpg", NodeKind::Image),
                (Some(0), "a/f.jpg", NodeKind::Image),
                (None, "Z", NodeKind::Folder),
                (Some(4), "Z/c.jpg", NodeKind::Image),
                (None, "b.jpg", NodeKind::Image),
            ]
        );
        assert_eq!(index.image_count, 4);
        for (position, node) in index.nodes.iter().enumerate() {
            assert_eq!(node.id as usize, position);
        }
    }

    #[test]
    fn class_index_reads_listed_label_files() {
        let data = dataset(
            &["images/x.jpg", "labels/custom/x.txt"],
            "image_path,label_path\nx.jpg,custom/x.txt\n",
        );
        let index = load(&data).expect("load").class_index();
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.entries["x.jpg"], vec![3]);
    }
}
