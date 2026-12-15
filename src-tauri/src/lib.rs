//! Collegamento tra il motore (spazio-core) e l'interfaccia.

mod update;

use rayon::prelude::*;
use serde::Serialize;
use spazio_core::{cleaner, drives, safety::Env, scan, suggest};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

/// Analisi già fatte, una per disco o cartella: si naviga senza ricalcolare.
#[derive(Default)]
struct AppState {
    scans: Mutex<HashMap<PathBuf, scan::Node>>,
    scanning: Mutex<Option<String>>,
    progress: Mutex<Option<Arc<scan::Progress>>>,
}

#[derive(Clone, Serialize)]
struct ProgressEvent {
    root: String,
    files: u64,
    bytes: u64,
}

/// La radice analizzata che contiene `path` (la più specifica).
fn root_for<'a>(scans: &'a HashMap<PathBuf, scan::Node>, path: &Path) -> Option<&'a PathBuf> {
    scans
        .keys()
        .filter(|r| spazio_core::safety::is_under(path, r))
        .max_by_key(|r| r.as_os_str().len())
}

#[derive(Clone, Serialize)]
struct ScanInfo {
    root: String,
    size: u64,
    files: u64,
}

/// Elenco delle analisi già in memoria.
#[tauri::command]
fn scanned(state: State<'_, AppState>) -> Vec<ScanInfo> {
    state
        .scans
        .lock()
        .unwrap()
        .iter()
        .map(|(r, t)| ScanInfo { root: r.to_string_lossy().into_owned(), size: t.size, files: t.files })
        .collect()
}

/// Analisi in corso, se c'è.
#[tauri::command]
fn scanning(state: State<'_, AppState>) -> Option<String> {
    state.scanning.lock().unwrap().clone()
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
    *state.scanning.lock().unwrap() = Some(path.clone());

    std::thread::spawn(move || {
        let start = Instant::now();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let (p, d, app) = (progress.clone(), done.clone(), app.clone());
            let root_s = root.to_string_lossy().into_owned();
            std::thread::spawn(move || {
                while !d.load(Ordering::Relaxed) {
                    let _ = app.emit(
                        "scan-progress",
                        ProgressEvent {
                            root: root_s.clone(),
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
        {
            use tauri::Manager;
            let state = app.state::<AppState>();
            if !cancelled {
                state.scans.lock().unwrap().insert(root.clone(), tree);
            }
            let mut sc = state.scanning.lock().unwrap();
            if sc.as_deref() == Some(&*root.to_string_lossy()) {
                *sc = None;
            }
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
    let scans = state.scans.lock().unwrap();
    let dir = PathBuf::from(&path);
    let root = root_for(&scans, &dir).ok_or("Questa cartella non è ancora stata analizzata")?;
    scan::list_children(&scans[root], root, &dir).ok_or_else(|| "Cartella non trovata".into())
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
async fn suggestions(root: String, state: State<'_, AppState>) -> Result<Vec<suggest::Suggestion>, String> {
    let scans = state.scans.lock().unwrap();
    let root = PathBuf::from(root);
    let tree = scans.get(&root).ok_or("Prima analizza questo disco")?;
    let env = Env::from_system();
    let o = suggest::Options::default();
    let mut out = suggest::basic(tree, &root, &env, &o);
    out.extend(suggest::duplicates(tree, &root, &env, &o));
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
    let mut scans = state.scans.lock().unwrap();
    for o in out.iter().filter(|o| o.ok) {
        let p = PathBuf::from(&o.path);
        // Aggiorna ogni analisi che contiene il file (es. disco intero e una sua cartella).
        let roots: Vec<PathBuf> =
            scans.keys().filter(|r| spazio_core::safety::is_under(&p, r)).cloned().collect();
        for r in roots {
            if let Some(t) = scans.get_mut(&r) {
                scan::remove(t, &r, &p);
            }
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
            scanned,
            scanning,
            start_scan,
            cancel_scan,
            list_dir,
            cache_report,
            clean_caches,
            suggestions,
            move_to_trash,
            update::check_update,
            update::install_update
        ])
        .run(tauri::generate_context!())
        .expect("errore all'avvio di SpazioLibero");
}
