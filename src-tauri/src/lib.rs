//! Collegamento tra il motore (spazio-core) e l'interfaccia.

mod auto;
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

/// Spazio per tipo di file dentro una cartella già analizzata.
#[tauri::command]
fn dir_categories(path: String, state: State<'_, AppState>) -> Result<Vec<(spazio_core::category::Category, u64)>, String> {
    let scans = state.scans.lock().unwrap();
    let dir = PathBuf::from(&path);
    let root = root_for(&scans, &dir).ok_or("Cartella non analizzata")?;
    let node = scan::find(&scans[root], root, &dir).ok_or("Cartella non trovata")?;
    Ok(scan::categories(node))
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

#[tauri::command]
async fn list_programs() -> Vec<spazio_core::programs::Program> {
    let env = Env::from_system();
    spazio_core::programs::list(env.windir.as_deref())
}

/// Avvia il disinstallatore ufficiale del programma (chiede conferma lui stesso).
#[tauri::command]
fn uninstall_program(id: String) -> Result<(), String> {
    spazio_core::programs::uninstall(&id)
}

use spazio_core::system;

/// Cartelle Immagini e Video dell'utente.
#[tauri::command]
fn media_folders() -> Vec<String> {
    let Some(up) = std::env::var_os("USERPROFILE").map(PathBuf::from) else { return vec![] };
    ["Pictures", "Videos", "Desktop", "Downloads"]
        .iter()
        .map(|d| up.join(d))
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Foto e video doppi in `root`. Se la cartella non è ancora stata analizzata, la analizza.
#[tauri::command]
async fn find_photos(root: String, state: State<'_, AppState>) -> Result<Vec<spazio_core::photos::Group>, String> {
    let root = PathBuf::from(root);
    let env = Env::from_system();
    let tree = {
        let scans = state.scans.lock().unwrap();
        root_for(&scans, &root).and_then(|r| scan::find(&scans[r], r, &root).cloned())
    };
    let tree = match tree {
        Some(t) => t,
        None => {
            if !root.is_dir() {
                return Err("Cartella non trovata".into());
            }
            let t = scan::scan(&root, &scan::Progress::default());
            state.scans.lock().unwrap().insert(root.clone(), t.clone());
            t
        }
    };
    Ok(spazio_core::photos::find(&tree, &root, &env))
}

#[tauri::command]
async fn hidden_space() -> system::HiddenSpace {
    system::measure()
}
#[tauri::command]
async fn empty_recycle_bin() -> Result<(), String> {
    system::empty_recycle_bin()
}
#[tauri::command]
async fn disable_hibernation() -> Result<(), String> {
    system::disable_hibernation()
}
#[tauri::command]
async fn delete_old_restore_points() -> Result<u64, String> {
    system::delete_old_restore_points()
}
#[tauri::command]
fn is_admin() -> bool {
    system::is_admin()
}
#[tauri::command]
fn relaunch_as_admin(app: AppHandle) -> Result<(), String> {
    system::relaunch_as_admin()?;
    app.exit(0);
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let auto_mode = std::env::args().any(|a| a == "--auto");
    let mut builder = tauri::Builder::default();
    if !auto_mode {
        // Una sola finestra: se SpazioLibero è già aperto, lo porta in primo piano.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            use tauri::Manager;
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }));
    }
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(AppState::default())
        .setup(move |app| {
            // Avvio pianificato: nessuna finestra, lavora e si chiude.
            if auto_mode {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    auto::scheduled_run(&handle);
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    handle.exit(0);
                });
                return Ok(());
            }
            let cfg = app.config().app.windows[0].clone();
            tauri::WebviewWindowBuilder::from_config(app.handle(), &cfg)?.build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_drives,
            scanned,
            scanning,
            start_scan,
            cancel_scan,
            list_dir,
            dir_categories,
            cache_report,
            clean_caches,
            suggestions,
            move_to_trash,
            list_programs,
            media_folders,
            find_photos,
            hidden_space,
            empty_recycle_bin,
            disable_hibernation,
            delete_old_restore_points,
            is_admin,
            relaunch_as_admin,
            uninstall_program,
            auto::get_settings,
            auto::set_settings,
            auto::auto_clean_now,
            auto::auto_clean_targets,
            update::check_update,
            update::install_update
        ])
        .run(tauri::generate_context!())
        .expect("errore all'avvio di SpazioLibero");
}
