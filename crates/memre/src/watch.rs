//! Keep the vault in sync with edits made outside memre (e.g. in $EDITOR).

use memre_core::Vault;
use notify::{EventKind, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, RwLock, mpsc};
use std::time::Duration;
use tokio::sync::broadcast;

/// Editors save in bursts (write temp file, rename, chmod), so wait this long
/// after the last event before re-reading.
const DEBOUNCE: Duration = Duration::from_millis(150);

pub fn spawn(vault: Arc<RwLock<Vault>>, changes: broadcast::Sender<String>) -> anyhow::Result<()> {
    let root = vault.read().unwrap().root().to_path_buf();
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx)?;
    watcher.watch(&root, RecursiveMode::NonRecursive)?;

    std::thread::Builder::new().name("memre-watch".into()).spawn(move || {
        let _watcher = watcher; // keep alive for the life of the thread
        while let Ok(first) = rx.recv() {
            let mut paths = BTreeSet::<PathBuf>::new();
            let mut collect = |res: notify::Result<notify::Event>| {
                if let Ok(ev) = res
                    && !matches!(ev.kind, EventKind::Access(_))
                {
                    paths.extend(ev.paths);
                }
            };
            collect(first);
            while let Ok(more) = rx.recv_timeout(DEBOUNCE) {
                collect(more);
            }

            let changed: Vec<PathBuf> = {
                let mut vault = vault.write().unwrap();
                let notes: Vec<PathBuf> = paths.into_iter().filter(|p| vault.is_note_path(p)).collect();
                // One index commit for the whole batch (a `git pull` can touch hundreds).
                match vault.reload_paths(notes.iter().map(PathBuf::as_path)) {
                    Ok(failed) => {
                        for (path, e) in &failed {
                            eprintln!("memre: {}: {e:#}", path.display());
                        }
                        notes.into_iter().filter(|p| !failed.iter().any(|(f, _)| f == p)).collect()
                    }
                    Err(e) => {
                        eprintln!("memre: {e:#}");
                        Vec::new()
                    }
                }
            };
            if !changed.is_empty() {
                let paths: Vec<String> = changed.iter().map(|p| p.display().to_string()).collect();
                let _ = changes.send(serde_json::json!({ "paths": paths }).to_string());
            }
        }
    })?;
    Ok(())
}
