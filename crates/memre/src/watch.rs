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

            let mut changed = Vec::new();
            {
                let mut vault = vault.write().unwrap();
                for path in &paths {
                    if !vault.is_note_path(path) {
                        continue;
                    }
                    match vault.reload_path(path) {
                        Ok(_) => changed.push(path.display().to_string()),
                        Err(e) => eprintln!("memre: {e:#}"),
                    }
                }
            }
            if !changed.is_empty() {
                let _ = changes.send(serde_json::json!({ "paths": changed }).to_string());
            }
        }
    })?;
    Ok(())
}
