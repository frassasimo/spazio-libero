//! Collegamento tra il motore (spazio-core) e l'interfaccia.

use rayon::prelude::*;
use serde::Serialize;
use spazio_core::{cleaner, drives, safety::Env, scan, suggest};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
struct Scanned {
    root: PathBuf,
    tree: Option<scan::Node>,
}

#[derive(Default)]
struct AppState {
    scanned: Mutex<Scanned>,
    progress: Mutex<Option<Arc<scan::Progress>>>,
}

#[derive(Clone, Serialize)]
struct ProgressEvent {
    files: u64,
    bytes: u64,
}

#[derive(Clone, Serialize)]
struct DoneEvent {
    root: String,
    size: u64,
    files: u64,
    seconds: f64,
    cancelled: bool,
}

#[tauri::command]
fn list_drives() -> Vec<drives::Drive> {
    drives::list()
}

/// Avvia la scansione in background. Manda "scan-progress" e alla fine "scan-done".
#[tauri::command]
fn start_scan(path: String, app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(format!("La cartella {path} non esiste"));
    }
    let progress = Arc::new(scan::Progress::default());
    {
        let mut slot = state.progress.lock().unwrap();
        if let Some(old) = slot.as_ref() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        *slot = Some(progress.clone());
    }

    std::thread::spawn(move || {
        let start = Instant::now();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let (p, d, app) = (progress.clone(), done.clone(), app.clone());
            std::thread::spawn(move || {
                while !d.load(Ordering::Relaxed) {
                    let _ = app.emit(
                        "scan-progress",
                        ProgressEvent {
                            files: p.files.load(Ordering::Relaxed),
                            bytes: p.bytes.load(Ordering::Relaxed),
                        },
                    );
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
        }
        let tree = scan::scan(&root, &progress);
        done.store(true, Ordering::Relaxed);
        let cancelled = progress.cancel.load(Ordering::Relaxed);
        let seconds = start.elapsed().as_secs_f64();
        let ev = DoneEvent {
            root: root.to_string_lossy().into_owned(),
            size: tree.size,
            files: tree.files,
            seconds,
            cancelled,
        };
        if !cancelled {
            use tauri::Manager;
            let state = app.state::<AppState>();
            let mut s = state.scanned.lock().unwrap();
            *s = Scanned { root, tree: Some(tree) };
        }
        let _ = app.emit("scan-done", ev);
    });
    Ok(())
}

#[tauri::command]
fn cancel_scan(state: State<'_, AppState>) {
    if let Some(p) = state.progress.lock().unwrap().as_ref() {
        p.cancel.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
fn list_dir(path: String, state: State<'_, AppState>) -> Result<Vec<scan::Item>, String> {
    let s = state.scanned.lock().unwrap();
    let tree = s.tree.as_ref().ok_or("Nessuna scansione fatta")?;
    scan::list_children(tree, &s.root, &PathBuf::from(&path)).ok_or_else(|| "Cartella non trovata".into())
}

#[tauri::command]
async fn cache_report() -> Vec<cleaner::CacheReport> {
    let env = Env::from_system();
    cleaner::known_targets(&env).par_iter().map(cleaner::measure).collect()
}

/// Pulisce solo le cache dell'elenco interno scelte dall'utente.
#[tauri::command]
async fn clean_caches(ids: Vec<String>) -> Vec<cleaner::CleanResult> {
    let env = Env::from_system();
    cleaner::known_targets(&env)
        .iter()
        .filter(|t| ids.iter().any(|i| i == t.id))
        .map(cleaner::clean)
        .collect()
}

#[tauri::command]
async fn suggestions(state: State<'_, AppState>) -> Result<Vec<suggest::Suggestion>, String> {
    let s = state.scanned.lock().unwrap();
    let tree = s.tree.as_ref().ok_or("Prima fai una scansione")?;
    let env = Env::from_system();
    let o = suggest::Options::default();
    let mut out = suggest::basic(tree, &s.root, &env, &o);
    out.extend(suggest::duplicates(tree, &s.root, &env, &o));
    Ok(out)
}

/// Sposta nel Cestino. I percorsi protetti vengono rifiutati dal motore.
#[tauri::command]
async fn move_to_trash(
    paths: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<spazio_core::safety::DeleteOutcome>, String> {
    let env = Env::from_system();
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let out = spazio_core::safety::move_to_trash(&paths, &env);
    let mut s = state.scanned.lock().unwrap();
    let root = s.root.clone();
    if let Some(tree) = s.tree.as_mut() {
        for o in out.iter().filter(|o| o.ok) {
            scan::remove(tree, &root, &PathBuf::from(&o.path));
        }
    }
    Ok(out)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            list_drives,
            start_scan,
            cancel_scan,
            list_dir,
            cache_report,
            clean_caches,
            suggestions,
            move_to_trash
        ])
        .run(tauri::generate_context!())
        .expect("errore all'avvio di SpazioLibero");
}
