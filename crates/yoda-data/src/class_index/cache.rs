//! The SQLite cache of the [`ClassIndex`]. Server side only: the browser
//! bundle shares the index types but never touches the cache.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::{
    ClassIndex, INDEX_DB_FILE, RefreshStats, extract_class_ids_from_label_file,
};
use crate::{FlatIndex, NodeKind, map_image_to_label_path};

/// (mtime in ns, size in bytes) of a label file; (0, 0) when it does not exist.
type LabelSignature = (i64, i64);

fn label_signature(label_path: &Path) -> LabelSignature {
    let Ok(meta) = fs::metadata(label_path) else { return (0, 0) };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    (mtime, meta.len() as i64)
}

fn encode_classes(ids: &[u32]) -> String {
    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

fn decode_classes(text: &str) -> Vec<u32> {
    text.split(',').filter_map(|part| part.parse().ok()).collect()
}

fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;
         CREATE TABLE IF NOT EXISTS images (
             path TEXT PRIMARY KEY,
             mtime_ns INTEGER NOT NULL,
             size INTEGER NOT NULL,
             classes TEXT NOT NULL
         );",
    )?;
    Ok(conn)
}

fn persist(
    conn: &mut Connection,
    scanned: &[(String, Vec<u32>)],
    signatures: &HashMap<String, LabelSignature>,
    stale: &[&String],
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut upsert = tx.prepare(
            "INSERT OR REPLACE INTO images (path, mtime_ns, size, classes) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (path, classes) in scanned {
            let (mtime, size) = signatures.get(path).copied().unwrap_or((0, 0));
            upsert.execute(rusqlite::params![
                path,
                mtime,
                size,
                encode_classes(classes)
            ])?;
        }
        let mut delete = tx.prepare("DELETE FROM images WHERE path = ?1")?;
        for path in stale {
            delete.execute([path.as_str()])?;
        }
    }
    tx.commit()
}

impl ClassIndex {
    /// Open (or create) the SQLite cache and bring it up to date.
    ///
    /// Persistence is best-effort: if the cache cannot be opened or written the
    /// index is still built in memory so startup never fails.
    pub fn load_or_build(
        image_root: &Path,
        label_root: &Path,
        flat_index: &FlatIndex,
    ) -> Self {
        let mut index = Self {
            entries: HashMap::new(),
            db_path: Some(label_root.join(INDEX_DB_FILE)),
        };
        index.refresh(image_root, label_root, flat_index);
        index
    }

    /// Re-synchronise with the label files on disk. Only labels whose
    /// mtime/size differ from the cached signature are re-read (in parallel).
    pub fn refresh(
        &mut self,
        image_root: &Path,
        label_root: &Path,
        flat_index: &FlatIndex,
    ) -> RefreshStats {
        let conn = self.db_path.as_deref().and_then(|p| open_db(p).ok());

        let mut cached: HashMap<String, (LabelSignature, Vec<u32>)> = HashMap::new();
        if let Some(conn) = &conn
            && let Ok(mut stmt) =
                conn.prepare("SELECT path, mtime_ns, size, classes FROM images")
            && let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?),
                    row.get::<_, String>(3)?,
                ))
            })
        {
            for (path, sig, classes) in rows.flatten() {
                cached.insert(path, (sig, decode_classes(&classes)));
            }
        }

        let mut entries: HashMap<String, Vec<u32>> = HashMap::new();
        let mut signatures: HashMap<String, LabelSignature> = HashMap::new();
        let mut todo: Vec<(String, PathBuf, LabelSignature)> = Vec::new();
        for node in flat_index.nodes.iter().filter(|n| n.kind == NodeKind::Image) {
            let image_abs = image_root.join(&node.path);
            let Ok(label_abs) =
                map_image_to_label_path(&image_abs, image_root, label_root)
            else {
                continue;
            };
            let sig = label_signature(&label_abs);
            match cached.get(&node.path) {
                Some((cached_sig, classes)) if *cached_sig == sig => {
                    entries.insert(node.path.clone(), classes.clone());
                }
                _ => todo.push((node.path.clone(), label_abs, sig)),
            }
            signatures.insert(node.path.clone(), sig);
        }

        let rescanned = todo.len();
        let workers =
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let chunk_size = todo.len().div_ceil(workers).max(1);
        let scanned: Vec<(String, Vec<u32>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = todo
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|(path, label, _)| {
                                (path.clone(), extract_class_ids_from_label_file(label))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).flatten().collect()
        });
        let stale: Vec<&String> = cached
            .keys()
            .filter(|path| !signatures.contains_key(path.as_str()))
            .collect();
        let removed = stale.len();

        if let Some(mut conn) = conn
            && (rescanned > 0 || removed > 0)
        {
            let _ = persist(&mut conn, &scanned, &signatures, &stale);
        }

        for (path, classes) in scanned {
            entries.insert(path, classes);
        }
        let total = entries.len();
        self.entries = entries;
        RefreshStats { total, rescanned, removed }
    }

    /// Record the classes of a single image after its labels were saved.
    pub fn update_entry(
        &mut self,
        image_rel: &str,
        label_path: &Path,
        class_ids: Vec<u32>,
    ) {
        if let Some(conn) = self.db_path.as_deref().and_then(|p| open_db(p).ok()) {
            let (mtime, size) = label_signature(label_path);
            let _ = conn.execute(
                "INSERT OR REPLACE INTO images (path, mtime_ns, size, classes) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![image_rel, mtime, size, encode_classes(&class_ids)],
            );
        }
        self.entries.insert(image_rel.to_owned(), class_ids);
    }
}
