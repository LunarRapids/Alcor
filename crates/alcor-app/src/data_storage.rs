//! On-demand portable `data/` storage inspection and safe per-category cleanup.
//! Only runs when the user explicitly expands the storage card or requests a refresh
//! (zero background I/O at startup or while collapsed).

use std::fs;
use std::path::{Path, PathBuf};

use crate::settings::{fault_trace_dir, portable_data_root, stutter_trace_dir};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataStorageItem {
    pub key: &'static str,
    pub bytes: u64,
    pub file_count: u64,
    pub cleanable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataStorageReport {
    pub root_dir: PathBuf,
    pub total_bytes: u64,
    pub items: Vec<DataStorageItem>,
}

/// Computes `(bytes, file_count)` for a file or directory without following symlinks/junctions.
fn measure_path(path: &Path, depth: u8) -> (u64, u64) {
    if depth > 8 {
        return (0, 0);
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if meta.file_type().is_symlink() {
        return (0, 0);
    }
    if meta.is_file() {
        return (meta.len(), 1);
    }
    if !meta.is_dir() {
        return (0, 0);
    }
    let Ok(entries) = fs::read_dir(path) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in entries.flatten() {
        let (b, c) = measure_path(&entry.path(), depth + 1);
        bytes = bytes.saturating_add(b);
        files = files.saturating_add(c);
    }
    (bytes, files)
}

/// Removes files inside a directory without deleting the root directory itself.
/// Skips currently locked files gracefully (e.g. an open active log file).
/// Returns `(deleted_files, failed_locked_files)`.
fn clear_dir_contents(dir: &Path, depth: u8) -> (u64, u64) {
    if depth > 6 {
        return (0, 0);
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut deleted = 0u64;
    let mut locked = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let (d, l) = clear_dir_contents(&p, depth + 1);
            deleted += d;
            locked += l;
            let _ = fs::remove_dir(&p);
        } else if meta.is_file() {
            if fs::remove_file(&p).is_ok() {
                deleted += 1;
            } else {
                locked += 1;
            }
        }
    }
    (deleted, locked)
}

/// Checks whether a filename belongs to Alcor's replay segment/temp files so cleaning a
/// user-chosen custom temp directory never deletes unrelated personal files.
fn is_alcor_replay_cache_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".alcorseg")
        || lower.ends_with(".alcortmp")
        || (lower.starts_with("alcor_replay_") && (lower.ends_with(".bin") || lower.ends_with(".tmp") || lower.ends_with(".mp4")))
        || (lower.starts_with("seg_") && lower.ends_with(".bin"))
        || lower == "seg.bin"
}

/// Safely removes only Alcor replay cache files inside a custom user directory (non-recursive).
fn clear_custom_replay_cache(dir: &Path) -> (u64, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut deleted = 0u64;
    let mut locked = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_alcor_replay_cache_file(&name) {
            continue;
        }
        if fs::remove_file(&p).is_ok() {
            deleted += 1;
        } else {
            locked += 1;
        }
    }
    (deleted, locked)
}

fn measure_custom_replay_cache(dir: &Path) -> (u64, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if is_alcor_replay_cache_file(&name) {
            bytes = bytes.saturating_add(meta.len());
            files = files.saturating_add(1);
        }
    }
    (bytes, files)
}

fn is_default_cache_dir(root: &Path, replay_cache: &Path) -> bool {
    let default_cache = root.join("cache");
    let a = fs::canonicalize(&default_cache).unwrap_or(default_cache);
    let b = fs::canonicalize(replay_cache).unwrap_or_else(|_| replay_cache.to_path_buf());
    a == b
}

fn replay_cache_path(configured_temp_dir: &str) -> PathBuf {
    let trimmed = configured_temp_dir.trim();
    if trimmed.is_empty() {
        portable_data_root().join("cache")
    } else {
        PathBuf::from(trimmed)
    }
}

fn config_files_in(root: &Path) -> (u64, u64) {
    let Ok(entries) = fs::read_dir(root) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        // Exclude signatures.json which is counted in its own cleanable bucket.
        if name == "signatures.json" {
            continue;
        }
        bytes = bytes.saturating_add(meta.len());
        files = files.saturating_add(1);
    }
    (bytes, files)
}

/// Scans all local Alcor data buckets synchronously (call on a background thread).
pub fn scan_local_data(replay_temp_dir: &str, log_dir: Option<&Path>) -> DataStorageReport {
    scan_local_data_at(
        &portable_data_root(),
        &replay_cache_path(replay_temp_dir),
        &fault_trace_dir(),
        &stutter_trace_dir(),
        log_dir,
    )
}

fn scan_local_data_at(
    root: &Path,
    replay_cache: &Path,
    fault_dir: &Path,
    stutter_dir: &Path,
    log_dir: Option<&Path>,
) -> DataStorageReport {
    let (rc_b, rc_c) = if is_default_cache_dir(root, replay_cache) {
        measure_path(replay_cache, 0)
    } else {
        measure_custom_replay_cache(replay_cache)
    };
    let (ft_b, ft_c) = measure_path(fault_dir, 0);
    let (st_b, st_c) = measure_path(stutter_dir, 0);
    let (sig_b, sig_c) = measure_path(&root.join("signatures.json"), 0);
    let logs_path = log_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.join("logs"));
    let (log_b, log_c) = measure_path(&logs_path, 0);
    let (cfg_b, cfg_c) = config_files_in(root);

    let items = vec![
        DataStorageItem {
            key: "replayCache",
            bytes: rc_b,
            file_count: rc_c,
            cleanable: true,
        },
        DataStorageItem {
            key: "faultTrace",
            bytes: ft_b,
            file_count: ft_c,
            cleanable: true,
        },
        DataStorageItem {
            key: "stutterTrace",
            bytes: st_b,
            file_count: st_c,
            cleanable: true,
        },
        DataStorageItem {
            key: "signatures",
            bytes: sig_b,
            file_count: sig_c,
            cleanable: true,
        },
        DataStorageItem {
            key: "logs",
            bytes: log_b,
            file_count: log_c,
            cleanable: true,
        },
        DataStorageItem {
            key: "config",
            bytes: cfg_b,
            file_count: cfg_c,
            cleanable: false,
        },
    ];
    let total_bytes = items.iter().fold(0u64, |acc, i| acc.saturating_add(i.bytes));
    DataStorageReport {
        root_dir: root.to_path_buf(),
        total_bytes,
        items,
    }
}

/// Cleans one cleanable category safely; refuses `"config"` or unknown keys.
pub fn clean_category(
    key: &str,
    replay_temp_dir: &str,
    log_dir: Option<&Path>,
    replay_or_record_busy: bool,
) -> Result<(), &'static str> {
    clean_category_at(
        key,
        &portable_data_root(),
        &replay_cache_path(replay_temp_dir),
        log_dir,
        replay_or_record_busy,
        true,
    )
}

/// Cleans all cleanable categories at once, skipping `replayCache` if capture is busy.
/// Returns `(cleaned_categories, skipped_replay_busy)`.
pub fn clean_all_cleanable(
    replay_temp_dir: &str,
    log_dir: Option<&Path>,
    replay_or_record_busy: bool,
) -> (usize, bool) {
    let mut cleaned = 0usize;
    let mut skipped_busy = false;
    for key in ["replayCache", "faultTrace", "stutterTrace", "signatures", "logs"] {
        match clean_category(key, replay_temp_dir, log_dir, replay_or_record_busy) {
            Ok(()) => cleaned += 1,
            Err("replay_busy") => skipped_busy = true,
            Err(_) => {}
        }
    }
    (cleaned, skipped_busy)
}

fn clean_category_at(
    key: &str,
    root: &Path,
    replay_cache: &Path,
    log_dir: Option<&Path>,
    replay_or_record_busy: bool,
    sync_engines: bool,
) -> Result<(), &'static str> {
    match key {
        "replayCache" => {
            if replay_or_record_busy {
                return Err("replay_busy");
            }
            let (deleted, locked) = if is_default_cache_dir(root, replay_cache) {
                clear_dir_contents(replay_cache, 0)
            } else {
                clear_custom_replay_cache(replay_cache)
            };
            if deleted == 0 && locked > 0 {
                return Err("locked");
            }
            Ok(())
        }
        "faultTrace" => {
            if sync_engines {
                crate::fault_trace::clear_all_history();
            } else {
                let _ = clear_dir_contents(&root.join("fault-trace"), 0);
            }
            Ok(())
        }
        "stutterTrace" => {
            if sync_engines {
                crate::stutter_trace::clear_all_events();
            } else {
                let _ = clear_dir_contents(&root.join("stutter-trace"), 0);
            }
            Ok(())
        }
        "signatures" => {
            let _ = fs::remove_file(root.join("signatures.json"));
            Ok(())
        }
        "logs" => {
            let logs_path = log_dir
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.join("logs"));
            let (deleted, locked) = clear_dir_contents(&logs_path, 0);
            if deleted == 0 && locked > 0 {
                return Err("locked");
            }
            Ok(())
        }
        "config" => Err("protected"),
        _ => Err("unknown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_buckets_and_refuses_to_clean_config() {
        let tmp = std::env::temp_dir().join(format!(
            "alcor-data-storage-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("cache")).unwrap();
        fs::create_dir_all(tmp.join("fault-trace")).unwrap();
        fs::create_dir_all(tmp.join("stutter-trace")).unwrap();
        fs::create_dir_all(tmp.join("logs")).unwrap();
        fs::write(tmp.join("cache/seg.bin"), vec![1u8; 4096]).unwrap();
        fs::write(tmp.join("fault-trace/ring.jsonl"), vec![2u8; 1024]).unwrap();
        fs::write(tmp.join("stutter-trace/events.json"), vec![3u8; 512]).unwrap();
        fs::write(tmp.join("signatures.json"), vec![4u8; 256]).unwrap();
        fs::write(tmp.join("logs/alcor.1.log"), vec![5u8; 128]).unwrap();
        fs::write(tmp.join("settings.json"), vec![6u8; 64]).unwrap();

        let report = scan_local_data_at(
            &tmp,
            &tmp.join("cache"),
            &tmp.join("fault-trace"),
            &tmp.join("stutter-trace"),
            Some(&tmp.join("logs")),
        );
        assert_eq!(report.total_bytes, 4096 + 1024 + 512 + 256 + 128 + 64);
        assert_eq!(
            clean_category_at("replayCache", &tmp, &tmp.join("cache"), None, true, false),
            Err("replay_busy")
        );
        assert_eq!(
            clean_category_at("config", &tmp, &tmp.join("cache"), None, false, false),
            Err("protected")
        );
        assert!(tmp.join("settings.json").exists());

        clean_category_at("replayCache", &tmp, &tmp.join("cache"), None, false, false).unwrap();
        clean_category_at("signatures", &tmp, &tmp.join("cache"), None, false, false).unwrap();
        let after = scan_local_data_at(
            &tmp,
            &tmp.join("cache"),
            &tmp.join("fault-trace"),
            &tmp.join("stutter-trace"),
            Some(&tmp.join("logs")),
        );
        assert_eq!(after.items.iter().find(|i| i.key == "replayCache").unwrap().bytes, 0);
        assert_eq!(after.items.iter().find(|i| i.key == "signatures").unwrap().bytes, 0);
        assert_eq!(after.items.iter().find(|i| i.key == "config").unwrap().bytes, 64);
        let _ = fs::remove_dir_all(&tmp);
    }
}
