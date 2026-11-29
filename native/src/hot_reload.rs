//! Watches the files mounted by the desktop storybook and asks it to reopen the active story after
//! a burst of compiler writes has settled.

use std::{
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const POLL_INTERVAL: Duration = Duration::from_millis(150);
const SETTLE_TIME: Duration = Duration::from_millis(300);

pub struct SourceWatch {
    changed: mpsc::Receiver<()>,
    stop: Arc<AtomicBool>,
}

impl SourceWatch {
    pub fn start(mut paths: Vec<PathBuf>) -> Self {
        paths.sort();
        paths.dedup();
        let (sender, changed) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        thread::Builder::new()
            .name("rur-story-watch".into())
            .spawn(move || {
                let mut current = fingerprint(&paths);
                let mut pending = None;
                while !thread_stop.load(Ordering::Acquire) {
                    thread::sleep(POLL_INTERVAL);
                    let next = fingerprint(&paths);
                    if next != current {
                        current = next;
                        pending = Some(Instant::now());
                    }
                    if pending.is_some_and(|at| at.elapsed() >= SETTLE_TIME) {
                        pending = None;
                        if sender.send(()).is_err() {
                            break;
                        }
                    }
                }
            })
            .ok();
        Self { changed, stop }
    }

    pub fn take_change(&self) -> bool {
        let mut changed = false;
        while self.changed.try_recv().is_ok() {
            changed = true;
        }
        changed
    }
}

impl Drop for SourceWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn fingerprint(paths: &[PathBuf]) -> u64 {
    let mut value = 0;
    for path in paths {
        value ^= fingerprint_path(path).rotate_left(7);
    }
    value
}

fn fingerprint_path(path: &Path) -> u64 {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    metadata.modified().ok().hash(&mut hasher);
    let own = hasher.finish();
    if !metadata.is_dir() {
        return own;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return own;
    };
    entries.flatten().fold(own, |value, entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(name.as_ref(), ".git" | ".cache" | "node_modules" | "target") {
            value
        } else {
            value ^ fingerprint_path(&entry.path()).rotate_left(1)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_changes_with_a_script_and_ignores_build_cache() {
        let root = std::env::temp_dir().join(format!("rur-hot-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".cache")).unwrap();
        std::fs::write(root.join("story.luau"), "return 1").unwrap();
        let before = fingerprint_path(&root);
        std::fs::write(root.join("story.luau"), "return 22").unwrap();
        let changed = fingerprint_path(&root);
        assert_ne!(before, changed);
        std::fs::write(root.join(".cache/generated"), "ignored").unwrap();
        assert_eq!(changed, fingerprint_path(&root));
        let _ = std::fs::remove_dir_all(root);
    }
}
