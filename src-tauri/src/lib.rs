//! Collegamento tra il motore (spazio-core) e l'interfaccia.

mod auto;
mod hist;
mod tray;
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
    /// Per ogni analisi, il riassunto di un'analisi precedente con cui confrontarla.
    baselines: Mutex<HashMap<PathBuf, spazio_core::history::Snapshot>>,
    /// Cartella scelta con «Analizza con SpazioLibero» all'avvio.
    start_path: Mutex<Option<String>>,
}

/// Scrive (o toglie) la voce del tasto destro di Esplora file con il percorso attuale
/// del programma (così resta giusta anche dopo un aggiornamento).
pub(crate) fn apply_explorer_menu(enabled: bool) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = spazio_core::shellmenu::set(enabled, &exe.to_string_lossy());
    }
}

/// La cartella da analizzare passata all'avvio (una volta sola).
#[tauri::command]
fn take_start_path(state: State<'_, AppState>) -> Option<String> {
    state.start_path.lock().unwrap().take()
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
    /// Fatta con la scansione lampo (indice del disco).
    fast: bool,
}

/// Prova la scansione lampo (disco NTFS intero, con l'amministratore); altrimenti quella normale.
fn scan_best(root: &Path, progress: &scan::Progress) -> (scan::Node, bool) {
    use spazio_core::fastscan;
    let ntfs = drives::list().iter().any(|d| {
        d.path.eq_ignore_ascii_case(&format!("{}\\", root.to_string_lossy().trim_end_matches(['\\', '/']))) && d.file_system.eq_ignore_ascii_case("NTFS")
    });
    if fastscan::is_volume_root(root) && ntfs && system::is_admin() {
        match fastscan::scan(root, progress) {
            Ok(t) => return (t, true),
            Err(e) => {
                eprintln!("scansione lampo non riuscita ({e}): uso quella normale");
                progress.files.store(0, Ordering::Relaxed);
                progress.bytes.store(0, Ordering::Relaxed);
            }
        }
    }
    (scan::scan(root, progress), false)
}

// ---------- "Cosa sta cambiando adesso" (registro USN, idea 20) ----------
static WATCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[derive(Clone, Serialize)]
struct Activity {
    drive: String,
    /// Spazio occupato in più negli ultimi minuti.
    bytes: u64,
    seconds: u64,
    /// Cartella dove si scrive di più ("" se non si sa).
    folder: String,
}

/// Dopo una scansione lampo segue il disco: se in pochi minuti si riempie di oltre
/// 500 MB lo dice, con la cartella dove si sta scrivendo.
#[cfg(windows)]
fn watch_drive(app: AppHandle, root: PathBuf) {
    let key = root.to_string_lossy().to_uppercase();
    {
        let mut w = WATCHED.lock().unwrap();
        if w.contains(&key) {
            return;
        }
        w.push(key);
    }
    std::thread::spawn(move || {
        const WINDOW: u64 = 180;
        let Ok(mut watcher) = spazio_core::fastscan::Watcher::new(&root) else { return };
        let mut free_hist: std::collections::VecDeque<(Instant, u64)> = Default::default();
        let mut touched: std::collections::VecDeque<(Instant, PathBuf)> = Default::default();
        let mut last_emit: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let now = Instant::now();
            for p in watcher.poll() {
                touched.retain(|(_, q)| q != &p);
                touched.push_back((now, p));
            }
            while touched.front().is_some_and(|(t, _)| now.duration_since(*t).as_secs() > WINDOW) {
                touched.pop_front();
            }
            if touched.len() > 20_000 {
                touched.drain(..touched.len() - 20_000);
            }
            let Some(free) = drives::free_space(&root) else { continue };
            free_hist.push_back((now, free));
            while free_hist.front().is_some_and(|(t, _)| now.duration_since(*t).as_secs() > WINDOW) {
                free_hist.pop_front();
            }
            let (t0, f0) = *free_hist.front().unwrap();
            let grew = f0.saturating_sub(free);
            let quiet = last_emit.is_none_or(|t| now.duration_since(t).as_secs() >= 30);
            if grew >= 500_000_000 && quiet {
                let sized: Vec<(String, u64)> = touched
                    .iter()
                    .filter_map(|(_, p)| std::fs::metadata(p).ok().map(|m| (p.to_string_lossy().into_owned(), m.len())))
                    .collect();
                let folder = spazio_core::fastscan::busiest(&sized, 4).into_iter().next().map(|(f, _)| f).unwrap_or_default();
                let _ = app.emit(
                    "disk-activity",
                    Activity { drive: root.to_string_lossy().into_owned(), bytes: grew, seconds: now.duration_since(t0).as_secs().max(5), folder },
                );
                last_emit = Some(now);
            }
        }
    });
}

#[cfg(not(windows))]
fn watch_drive(_app: AppHandle, _root: PathBuf) {}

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
        let (tree, fast) = scan_best(&root, &progress);
        done.store(true, Ordering::Relaxed);
        let cancelled = progress.cancel.load(Ordering::Relaxed);
        let seconds = start.elapsed().as_secs_f64();
        let ev = DoneEvent {
            root: root.to_string_lossy().into_owned(),
            size: tree.size,
            files: tree.files,
            seconds,
            cancelled,
            fast,
        };
        if fast && !cancelled {
            watch_drive(app.clone(), root.clone());
        }
        {
            use tauri::Manager;
            let state = app.state::<AppState>();
            if !cancelled {
                match hist::after_scan(&app, &root, &tree) {
                    Some(b) => state.baselines.lock().unwrap().insert(root.clone(), b),
                    None => state.baselines.lock().unwrap().remove(&root),
                };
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

#[derive(Serialize)]
struct Growth {
    /// Data dell'analisi con cui si confronta (0 se non c'è).
    since: u64,
    /// Variazione della cartella stessa.
    total: Option<i64>,
    /// Percorso completo -> variazione, solo per le cartelle che si possono confrontare.
    items: HashMap<String, i64>,
    /// Le cartelle cresciute di più in tutta l'analisi.
    top: Vec<(String, i64)>,
}

fn rel_key(root: &Path, p: &Path) -> Option<String> {
    let rel = p.strip_prefix(root).ok()?;
    Some(
        rel.components()
            .filter_map(|c| match c {
                std::path::Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\\"),
    )
}

/// Quanto sono cresciute le cartelle rispetto all'analisi precedente.
#[tauri::command]
fn dir_growth(path: String, state: State<'_, AppState>) -> Growth {
    let empty = Growth { since: 0, total: None, items: HashMap::new(), top: vec![] };
    let scans = state.scans.lock().unwrap();
    let dir = PathBuf::from(&path);
    let Some(root) = root_for(&scans, &dir).cloned() else { return empty };
    let baselines = state.baselines.lock().unwrap();
    let Some(base) = baselines.get(&root) else { return empty };
    let tree = &scans[&root];
    let Some(node) = scan::find(tree, &root, &dir) else { return empty };
    let Some(rel) = rel_key(&root, &dir) else { return empty };
    let delta = |key: &str, now: u64| -> Option<i64> {
        match base.sizes.get(key) {
            Some(&old) => Some(now as i64 - old as i64),
            // cartella nuova (o sotto i 100 MB l'altra volta): solo se ora è grande
            None if now >= 1_000_000_000 => Some(now as i64 - 100_000_000),
            None => None,
        }
    };
    let mut items = HashMap::new();
    for c in node.children.iter().filter(|c| c.is_dir) {
        let key = if rel.is_empty() { c.name.to_string() } else { format!("{rel}\\{}", c.name) };
        if let Some(d) = delta(&key, c.on_disk) {
            items.insert(dir.join(&*c.name).to_string_lossy().into_owned(), d);
        }
    }
    let now_snap = spazio_core::history::snapshot_of(tree, 0, 100_000_000, 5);
    let top = spazio_core::history::grown(base, &now_snap, 500_000_000)
        .into_iter()
        .map(|(k, d)| (root.join(k.replace('\\', std::path::MAIN_SEPARATOR_STR)).to_string_lossy().into_owned(), d))
        .collect();
    Growth { since: base.t, total: base.sizes.get(&rel).map(|&o| node.on_disk as i64 - o as i64), items, top }
}

/// Previsione "disco pieno tra..." per ogni disco, dallo storico dello spazio libero.
#[tauri::command]
async fn forecasts(app: AppHandle) -> Vec<spazio_core::history::Forecast> {
    tauri::async_runtime::spawn_blocking(move || hist::forecasts(&app)).await.unwrap_or_default()
}

/// Cerca dentro una cartella già analizzata (anche "i 100 file più grandi").
#[tauri::command]
fn search_files(path: String, mut query: spazio_core::search::Query, state: State<'_, AppState>) -> Result<Vec<spazio_core::search::Hit>, String> {
    let scans = state.scans.lock().unwrap();
    let dir = PathBuf::from(&path);
    let root = root_for(&scans, &dir).ok_or("Prima analizza questo disco")?;
    let node = scan::find(&scans[root], root, &dir).ok_or("Cartella non trovata")?;
    query.now = hist::now();
    Ok(spazio_core::search::search(node, &dir, &query))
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

#[derive(Clone, Serialize)]
struct MoveProgress {
    done: u64,
    total: u64,
    current: String,
}

/// Sposta file e cartelle in `dest` (creandola se manca e se la cartella sopra esiste).
/// Aggiorna le analisi in memoria senza ricalcolare.
#[tauri::command]
async fn move_items(
    paths: Vec<String>,
    dest: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<spazio_core::mover::MoveOutcome>, String> {
    use spazio_core::mover;
    let dest = PathBuf::from(dest);
    if !dest.is_dir() {
        // Crea le cartelle mancanti, ma solo su un disco che esiste.
        match dest.ancestors().last() {
            Some(_) if dest.ancestors().skip(1).any(|a| a.is_dir()) => {
                std::fs::create_dir_all(&dest).map_err(|e| format!("Impossibile creare la cartella: {e}"))?
            }
            _ => return Err("La cartella di destinazione non esiste".into()),
        }
    }
    let srcs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    // copie dei nodi, per aggiornare le analisi dopo lo spostamento
    let nodes: Vec<Option<scan::Node>> = {
        let scans = state.scans.lock().unwrap();
        srcs.iter()
            .map(|p| root_for(&scans, p).and_then(|r| scan::take_copy(&scans[r], r, p)))
            .collect()
    };
    let env = Env::from_system();
    let total: u64 = srcs.iter().map(|p| mover::total_size(p)).sum();
    let (app2, dest2) = (app.clone(), dest.clone());
    let outcomes = tauri::async_runtime::spawn_blocking(move || {
        let mut done = 0u64;
        let mut last = Instant::now();
        srcs.iter()
            .map(|p| {
                let current = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                mover::move_one(p, &dest2, &env, &mut |n| {
                    done += n;
                    if last.elapsed() > Duration::from_millis(150) {
                        last = Instant::now();
                        let _ = app2.emit("move-progress", MoveProgress { done, total, current: current.clone() });
                    }
                })
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())?;

    let mut scans = state.scans.lock().unwrap();
    for (o, node) in outcomes.iter().zip(nodes) {
        if !o.ok {
            continue;
        }
        let from = PathBuf::from(&o.from);
        let to = PathBuf::from(&o.to);
        let roots: Vec<PathBuf> = scans.keys().cloned().collect();
        for r in &roots {
            let t = scans.get_mut(r).unwrap();
            if spazio_core::safety::is_under(&from, r) {
                scan::remove(t, r, &from);
            }
            if let Some(mut n) = node.clone() {
                if spazio_core::safety::is_under(&dest, r) {
                    n.name = to.file_name().unwrap_or_default().to_string_lossy().into_owned().into_boxed_str();
                    if !scan::insert(t, r, &dest, n.clone()) {
                        // la cartella nuova non era nell'albero: la aggiunge sotto la sua cartella
                        if let (Some(parent), Some(dname)) = (dest.parent(), dest.file_name()) {
                            let folder = scan::Node {
                                name: dname.to_string_lossy().into_owned().into_boxed_str(),
                                size: 0,
                                on_disk: 0,
                                cloud_bytes: 0,
                                is_dir: true,
                                modified: 0,
                                files: 0,
                                children: vec![],
                                unreadable: false,
                            };
                            if scan::insert(t, r, parent, folder) {
                                scan::insert(t, r, &dest, n);
                            }
                        }
                    }
                }
            }
        }
    }
    // conta solo quello che è uscito dal disco (spostare nello stesso disco non libera niente)
    let drive = |p: &str| spazio_core::programs::drive_of(p).unwrap_or_default();
    hist::freed_add(&app, outcomes.iter().filter(|o| o.ok && drive(&o.from) != drive(&o.to)).map(|o| o.bytes).sum());
    Ok(outcomes)
}

#[derive(Serialize)]
struct BinItem {
    #[serde(flatten)]
    item: spazio_core::recycle::Trashed,
    /// Se l'ha messo SpazioLibero: da quale pulizia.
    ours: Option<String>,
    /// Quando si svuota da solo (secondi dal 1970), per gli elementi di SpazioLibero.
    expires: u64,
}

#[tauri::command]
async fn recycle_list(app: AppHandle) -> Vec<BinItem> {
    let journal = hist::journal(&app);
    spazio_core::recycle::list_in(&spazio_core::recycle::user_bins())
        .into_iter()
        .map(|item| {
            let e = journal.iter().find(|e| spazio_core::undo::matches(e, &item));
            BinItem {
                ours: e.map(|e| e.label.clone()),
                expires: e.map(|e| e.t + spazio_core::undo::KEEP_SECS).unwrap_or(0),
                item,
            }
        })
        .collect()
}

#[derive(Serialize)]
struct RecycleResult {
    id: String,
    ok: bool,
    message: String,
}

#[tauri::command]
async fn recycle_restore(ids: Vec<String>) -> Vec<RecycleResult> {
    ids.into_iter()
        .map(|id| match spazio_core::recycle::restore(&id) {
            Ok(to) => RecycleResult { id, ok: true, message: to },
            Err(e) => RecycleResult { id, ok: false, message: e },
        })
        .collect()
}

#[tauri::command]
async fn recycle_purge(ids: Vec<String>, app: AppHandle) -> Vec<RecycleResult> {
    ids.into_iter()
        .map(|id| match spazio_core::recycle::purge(&id) {
            Ok(n) => {
                hist::freed_add(&app, n);
                RecycleResult { id, ok: true, message: n.to_string() }
            }
            Err(e) => RecycleResult { id, ok: false, message: e },
        })
        .collect()
}

/// Consigli dell'esperto offline per i percorsi indicati.
#[tauri::command]
fn advise(paths: Vec<String>) -> Vec<spazio_core::advisor::Advice> {
    paths
        .iter()
        .map(|p| {
            let p = PathBuf::from(p);
            let is_dir = std::fs::symlink_metadata(&p).map(|m| m.is_dir()).unwrap_or(false);
            spazio_core::advisor::advise_existing(&p, is_dir)
        })
        .collect()
}

#[tauri::command]
async fn cache_report() -> Vec<cleaner::CacheReport> {
    let env = Env::from_system();
    let running = spazio_core::apps::running();
    cleaner::known_targets(&env)
        .par_iter()
        .map(|t| cleaner::CacheReport { running: cleaner::app_is_open(t, &running), ..cleaner::measure(t) })
        .collect()
}

/// Foto e video delle chat e altre cartelle pesanti delle app (solo misura).
#[tauri::command]
async fn app_media() -> Vec<spazio_core::apps::AppMedia> {
    tauri::async_runtime::spawn_blocking(|| spazio_core::apps::media(&Env::from_system())).await.unwrap_or_default()
}

/// Apre in Esplora file la cartella di un'app (solo quelle conosciute).
#[tauri::command]
fn open_app_folder(id: String) -> Result<(), String> {
    let p = spazio_core::apps::media_path(&Env::from_system(), &id).ok_or("Cartella non trovata")?;
    std::process::Command::new("explorer").arg(p).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Pulisce solo le cache dell'elenco interno scelte dall'utente.
/// Le voci gialle vanno nel Cestino (Annulla per 7 giorni) e si annotano.
#[tauri::command]
async fn clean_caches(ids: Vec<String>, app: AppHandle) -> Vec<cleaner::CleanResult> {
    let env = Env::from_system();
    let running = spazio_core::apps::running();
    cleaner::known_targets(&env)
        .iter()
        .filter(|t| ids.iter().any(|i| i == t.id))
        .map(|t| {
            // Con il programma aperto la cache è in uso: pulirla potrebbe romperlo.
            if cleaner::app_is_open(t, &running) {
                return cleaner::CleanResult { id: t.id.to_string(), blocked: t.close_app.map(String::from), ..Default::default() };
            }
            let r = cleaner::clean(t);
            hist::journal_add(&app, &r.trashed, t.name);
            hist::freed_add(&app, r.freed);
            r
        })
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

/// Giochi di Steam ed Epic con spazio, disco e ultima partita.
#[tauri::command]
async fn list_games() -> Vec<spazio_core::games::Game> {
    tauri::async_runtime::spawn_blocking(|| {
        let env = Env::from_system();
        spazio_core::games::list(
            spazio_core::cleaner::steam_path().as_deref(),
            spazio_core::games::epic_manifests().as_deref(),
            env.windir.as_deref(),
        )
    })
    .await
    .unwrap_or_default()
}

/// Apre il gioco nel suo launcher (Steam: pagina del gioco o disinstalla; Epic: libreria).
#[tauri::command]
fn open_game_launcher(launcher: String, id: String, action: String) -> Result<(), String> {
    let url = spazio_core::games::launcher_url(&launcher, &id, &action).ok_or("Gioco non valido")?;
    std::process::Command::new("explorer").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Stima della compressione di una cartella, con il motivo se non si può fare.
#[derive(Serialize)]
struct CompressInfo {
    #[serde(flatten)]
    estimate: spazio_core::compress::Estimate,
    blocked: String,
    /// Già compressa da SpazioLibero.
    ours: bool,
}

fn compress_check(path: &Path) -> Result<(), String> {
    let fs_name = drives::list()
        .into_iter()
        .find(|d| spazio_core::safety::is_under(path, Path::new(&d.path)))
        .map(|d| d.file_system)
        .unwrap_or_default();
    let env = Env::from_system();
    spazio_core::compress::check(path, &fs_name, env.windir.as_deref(), &spazio_core::onedrive::roots())
}

#[tauri::command]
async fn compress_estimate(path: String, app: AppHandle) -> CompressInfo {
    tauri::async_runtime::spawn_blocking(move || {
        let p = PathBuf::from(&path);
        let blocked = compress_check(&p).err().unwrap_or_default();
        let estimate = spazio_core::compress::estimate(&p);
        let ours = hist::compressed(&app).iter().any(|e| e.path.eq_ignore_ascii_case(&path));
        CompressInfo { estimate, blocked, ours }
    })
    .await
    .unwrap_or(CompressInfo { estimate: Default::default(), blocked: "Errore".into(), ours: false })
}

/// Comprime (on = true) o decomprime una cartella. Restituisce lo stato dopo.
#[tauri::command]
async fn compress_folder(path: String, on: bool, app: AppHandle) -> Result<spazio_core::compress::Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = PathBuf::from(&path);
        let before = spazio_core::compress::status(&p).on_disk;
        if on {
            compress_check(&p)?;
            spazio_core::compress::compress(&p)?;
        } else {
            spazio_core::compress::decompress(&p)?;
        }
        hist::compressed_set(&app, &path, on);
        let after = spazio_core::compress::status(&p);
        hist::freed_add(&app, before.saturating_sub(after.on_disk));
        Ok(after)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Una cartella copiata su più dischi, con la copia che conviene togliere.
#[derive(Serialize)]
struct FolderDup {
    #[serde(flatten)]
    dup: spazio_core::dupdirs::DirDup,
    /// Indice della copia sul disco più pieno.
    remove: usize,
    /// Dischi interni (lì il Cestino c'è: sulle chiavette si eliminerebbe per sempre).
    fixed: Vec<String>,
}

/// Cartelle intere uguali su dischi diversi, dalle analisi fatte.
#[tauri::command]
async fn folder_dupes(app: AppHandle) -> Vec<FolderDup> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<AppState>();
        let mut groups = {
            let scans = state.scans.lock().unwrap();
            let trees: Vec<(&Path, &scan::Node)> = scans.iter().map(|(p, n)| (p.as_path(), n)).collect();
            spazio_core::dupdirs::find(&trees)
        };
        groups.truncate(30);
        // controllo a campione del contenuto (in parallelo)
        use rayon::prelude::*;
        groups.par_iter_mut().for_each(|g| {
            let paths: Vec<&Path> = g.copies.iter().map(|c| Path::new(&c.path)).collect();
            g.verified = spazio_core::dupdirs::verify(&paths);
        });
        let ds = drives::list();
        let fill = |d: &str| {
            ds.iter().find(|x| x.path.eq_ignore_ascii_case(d)).map(|x| if x.total > 0 { (x.total - x.free) as f64 / x.total as f64 * 100.0 } else { 0.0 }).unwrap_or(0.0)
        };
        let fixed: Vec<String> = ds.iter().filter(|d| d.kind == "fixed" && d.media != "usb" && d.media != "sd").map(|d| d.path.clone()).collect();
        groups
            .into_iter()
            .filter(|g| g.verified)
            .map(|g| FolderDup { remove: spazio_core::dupdirs::suggest_remove(&g.copies, &fill), dup: g, fixed: fixed.clone() })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Mette nel Cestino una copia doppia, solo se l'altra copia esiste ancora ed è uguale.
#[tauri::command]
async fn trash_dup_copy(
    remove: String,
    keep: String,
    state: State<'_, AppState>,
) -> Result<Vec<spazio_core::safety::DeleteOutcome>, String> {
    let (r, k) = (remove.clone(), keep.clone());
    let same = tauri::async_runtime::spawn_blocking(move || spazio_core::dupdirs::verify(&[Path::new(&k), Path::new(&r)]))
        .await
        .unwrap_or(false);
    if !same {
        return Err("Le due copie non sono più uguali (o una non c'è più): non tolgo niente.".into());
    }
    let d = spazio_core::programs::drive_of(&remove).unwrap_or_default();
    let fixed = drives::list().iter().any(|x| x.path.eq_ignore_ascii_case(&d) && x.kind == "fixed" && x.media != "usb" && x.media != "sd");
    if !fixed {
        return Err("Su questo disco non c'è il Cestino: elimina la copia a mano solo se sei sicuro.".into());
    }
    move_to_trash(vec![remove], state).await
}

/// Cartelle con foto e video vecchi da archiviare, dall'analisi del disco.
#[tauri::command]
fn archive_candidates(drive: String, older_days: u64, state: State<'_, AppState>) -> Result<Vec<spazio_core::archive::CandFolder>, String> {
    let scans = state.scans.lock().unwrap();
    let root = PathBuf::from(&drive);
    let trees: Vec<(&PathBuf, &scan::Node)> = scans.iter().filter(|(r, _)| spazio_core::safety::is_under(r, &root)).collect();
    if trees.is_empty() {
        return Err("Analizza prima il disco in Esplora: poi ti dico quali foto e video vecchi puoi archiviare.".into());
    }
    // l'analisi più ampia (di solito il disco intero)
    let (r, t) = trees.iter().min_by_key(|(r, _)| r.as_os_str().len()).unwrap();
    Ok(spazio_core::archive::candidates(t, r, older_days, hist::now()))
}

#[derive(Serialize)]
struct ArchiveResult {
    copied: u64,
    bytes: u64,
    failed: Vec<spazio_core::archive::Copied>,
    disk: String,
}

/// Copia sul disco esterno, controlla ogni copia, aggiorna il catalogo e mette gli
/// originali nel Cestino (Annulla per 7 giorni).
#[tauri::command]
async fn archive_run(
    drive: String,
    folders: Vec<String>,
    older_days: u64,
    dest: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ArchiveResult, String> {
    let cands = archive_candidates(drive.clone(), older_days, state.clone())?;
    let files: Vec<(PathBuf, u64)> = cands.into_iter().filter(|c| folders.iter().any(|f| f.eq_ignore_ascii_case(&c.folder))).flat_map(|c| c.files).collect();
    if files.is_empty() {
        return Err("Nessun file da archiviare".into());
    }
    let d = drives::list().into_iter().find(|x| x.path.eq_ignore_ascii_case(&dest)).ok_or("Disco esterno non trovato")?;
    if d.path.eq_ignore_ascii_case(&drive) {
        return Err("Scegli un disco diverso da quello da liberare".into());
    }
    let total: u64 = files.iter().map(|f| f.1).sum();
    if d.free < total + 500_000_000 {
        return Err(format!("Spazio insufficiente su {}: servono {}, liberi {}", d.path.trim_end_matches('\\'), spazio_core::suggest::human(total), spazio_core::suggest::human(d.free)));
    }
    let (app2, dpath) = (app.clone(), d.path.clone());
    let thumbs = hist::catalog_dir(&app).unwrap_or_default();
    let (copied, entries) = tauri::async_runtime::spawn_blocking(move || {
        let (mut done, mut last) = (0u64, Instant::now());
        let mut out = Vec::new();
        let mut entries = Vec::new();
        for (p, _) in &files {
            let current = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let c = spazio_core::archive::copy_verified(p, Path::new(&dpath), &mut |n| {
                done += n;
                if last.elapsed() > Duration::from_millis(150) {
                    last = Instant::now();
                    let _ = app2.emit("move-progress", MoveProgress { done, total, current: current.clone() });
                }
            });
            if c.ok {
                let modified = std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                entries.push(spazio_core::archive::Entry {
                    name: current,
                    original: c.source.clone(),
                    dest: c.dest.clone(),
                    size: c.size,
                    modified,
                    disk_label: String::new(),
                    disk_serial: 0,
                    archived: hist::now(),
                    thumb: spazio_core::archive::make_thumb(p, &thumbs),
                });
            }
            out.push(c);
        }
        (out, entries)
    })
    .await
    .map_err(|e| e.to_string())?;
    let label = if d.label.is_empty() { format!("Disco {}", d.path.trim_end_matches('\\')) } else { d.label.clone() };
    hist::catalog_add(&app, entries.into_iter().map(|mut e| { e.disk_label = label.clone(); e.disk_serial = d.serial; e }).collect());
    let ok: Vec<String> = copied.iter().filter(|c| c.ok).map(|c| c.source.clone()).collect();
    let bytes = copied.iter().filter(|c| c.ok).map(|c| c.size).sum();
    // originali nel Cestino, annotati per Annulla (7 giorni)
    let trashed = move_to_trash(ok.clone(), state).await.unwrap_or_default();
    let items: Vec<(PathBuf, u64)> = trashed
        .iter()
        .filter(|o| o.ok)
        .filter_map(|o| copied.iter().find(|c| c.source == o.path).map(|c| (PathBuf::from(&o.path), c.size)))
        .collect();
    hist::journal_add(&app, &items, &format!("Archiviato su {label}"));
    Ok(ArchiveResult { copied: ok.len() as u64, bytes, failed: copied.into_iter().filter(|c| !c.ok).collect(), disk: label })
}

#[derive(Serialize)]
struct CatalogHit {
    #[serde(flatten)]
    entry: spazio_core::archive::Entry,
    /// Lettera del disco se è collegato adesso ("" se scollegato).
    connected: String,
    thumb_data: String,
}

#[derive(Serialize)]
struct CatalogInfo {
    count: u64,
    bytes: u64,
    disks: Vec<String>,
    hits: Vec<CatalogHit>,
}

/// Cerca nel catalogo dell'archivio (funziona anche a disco scollegato).
#[tauri::command]
async fn catalog_search(query: String, app: AppHandle) -> CatalogInfo {
    tauri::async_runtime::spawn_blocking(move || {
        let list = hist::catalog(&app);
        let ds = drives::list();
        let dir = hist::catalog_dir(&app).unwrap_or_default();
        let mut disks: Vec<String> = list.iter().map(|e| e.disk_label.clone()).collect();
        disks.sort();
        disks.dedup();
        let hits = if query.trim().is_empty() { vec![] } else { spazio_core::archive::search(&list, &query, 60) }
            .into_iter()
            .map(|e| CatalogHit {
                connected: ds.iter().find(|d| d.serial != 0 && d.serial == e.disk_serial).map(|d| d.path.clone()).unwrap_or_default(),
                thumb_data: spazio_core::archive::thumb_data(&dir, &e.thumb),
                entry: e.clone(),
            })
            .collect();
        CatalogInfo { count: list.len() as u64, bytes: list.iter().map(|e| e.size).sum(), disks, hits }
    })
    .await
    .unwrap_or(CatalogInfo { count: 0, bytes: 0, disks: vec![], hits: vec![] })
}

/// Mostra in Esplora file un file archiviato (se il disco è collegato).
#[tauri::command]
fn catalog_open(drive: String, dest: String) -> Result<(), String> {
    let p = PathBuf::from(format!("{}{}", drive.trim_end_matches('\\'), dest));
    if !p.exists() {
        return Err("Non trovo il file sul disco: forse è stato spostato.".into());
    }
    std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Salute dei dischi fisici (usura, temperatura, errori) letta da Windows.
#[tauri::command]
async fn disk_health() -> Vec<spazio_core::health::DiskHealth> {
    tauri::async_runtime::spawn_blocking(spazio_core::health::check).await.unwrap_or_default()
}

/// Riassunto della settimana per Bit.
#[tauri::command]
fn weekly_summary(app: AppHandle) -> Vec<String> {
    hist::weekly(&app)
}

/// Quanto spazio SpazioLibero ha liberato in tutto.
#[tauri::command]
fn freed_total(app: AppHandle) -> hist::Freed {
    hist::freed(&app)
}

/// Cartelle compresse da SpazioLibero.
#[tauri::command]
fn compressed_folders(app: AppHandle) -> Vec<String> {
    hist::compressed(&app).into_iter().map(|e| e.path).collect()
}

/// Avvia il disinstallatore ufficiale del programma (chiede conferma lui stesso).
#[tauri::command]
fn uninstall_program(id: String) -> Result<(), String> {
    spazio_core::programs::uninstall(&id)
}

use spazio_core::system;

/// Cartelle Immagini, Video, Desktop e Download dell'utente, dove sono davvero
/// (anche quando il backup di OneDrive le ha spostate).
#[tauri::command]
fn media_folders() -> Vec<String> {
    spazio_core::folders::media_folders().into_iter().map(|p| p.to_string_lossy().into_owned()).collect()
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

#[derive(Serialize)]
struct VideoMove {
    /// Elementi dentro la cartella Video da spostare (file e cartelle senza file solo online).
    paths: Vec<String>,
    folder: String,
    bytes: u64,
    dest: String,
    dest_label: String,
    dest_free: u64,
}

#[derive(Serialize)]
struct OneDrivePlan {
    root: String,
    /// Cartelle che occupano spazio sul PC (dalla più pesante).
    folders: Vec<spazio_core::onedrive::Candidate>,
}

#[derive(Serialize)]
struct PlanData {
    drive: drives::Drive,
    is_admin: bool,
    system_drive: bool,
    recycle_bytes: u64,
    caches: Vec<cleaner::CacheReport>,
    hidden: Option<system::HiddenSpace>,
    hogs: Vec<spazio_core::hogs::Hog>,
    videos: Option<VideoMove>,
    onedrive: Vec<OneDrivePlan>,
    unused_programs: u64,
    unused_programs_bytes: u64,
}

fn on_drive(p: &Path, root: &str) -> bool {
    p.to_string_lossy().to_lowercase().starts_with(&root.to_lowercase())
}

/// Cartelle OneDrive sul disco `root` e quanto occupano (dalle analisi in memoria,
/// altrimenti con una scansione veloce che legge solo gli attributi).
fn onedrive_plan(root: &str, state: &AppState) -> Vec<OneDrivePlan> {
    spazio_core::onedrive::roots()
        .into_iter()
        .filter(|r| on_drive(r, root))
        .map(|od| {
            let from_scan = {
                let scans = state.scans.lock().unwrap();
                root_for(&scans, &od).and_then(|r| scan::find(&scans[r], r, &od).cloned())
            };
            let tree = from_scan.unwrap_or_else(|| scan::scan(&od, &scan::Progress::default()));
            OneDrivePlan {
                root: od.to_string_lossy().into_owned(),
                folders: spazio_core::onedrive::candidates(&tree, &od, 200_000_000),
            }
        })
        .collect()
}

/// Rende "solo online" file e cartelle di OneDrive (comando ufficiale attrib +U).
#[tauri::command]
async fn onedrive_free(paths: Vec<String>) -> Vec<spazio_core::safety::DeleteOutcome> {
    tauri::async_runtime::spawn_blocking(move || {
        let roots = spazio_core::onedrive::roots();
        paths
            .into_iter()
            .map(|p| match spazio_core::onedrive::free_up(Path::new(&p), &roots) {
                Ok(()) => spazio_core::safety::DeleteOutcome { path: p, ok: true, message: "Solo online".into() },
                Err(e) => spazio_core::safety::DeleteOutcome { path: p, ok: false, message: e },
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Le cartelle personali (Documenti, Download...) con dimensione e dischi dove spostarle.
#[derive(Serialize)]
struct KnownFolders {
    folders: Vec<spazio_core::knownfolders::Folder>,
    /// Dischi interni dove si possono spostare.
    targets: Vec<drives::Drive>,
}

#[tauri::command]
async fn known_folders() -> KnownFolders {
    tauri::async_runtime::spawn_blocking(|| {
        let folders = spazio_core::knownfolders::list(&spazio_core::onedrive::roots());
        let targets = drives::list().into_iter().filter(|d| d.kind == "fixed" && d.media != "usb" && d.media != "sd").collect();
        KnownFolders { folders, targets }
    })
    .await
    .unwrap_or(KnownFolders { folders: vec![], targets: vec![] })
}

/// Sposta una cartella personale su un altro disco interno (copia, controlla,
/// cambia il percorso in Windows, poi toglie l'originale).
#[tauri::command]
async fn move_known_folder(id: String, dest: String, app: AppHandle) -> Result<spazio_core::knownfolders::Moved, String> {
    use spazio_core::knownfolders as kf;
    let k = kf::Kind::from_id(&id).ok_or("Cartella sconosciuta")?;
    let app2 = app.clone();
    let moved = tauri::async_runtime::spawn_blocking(move || {
        let d = drives::list().into_iter().find(|x| x.path.eq_ignore_ascii_case(&dest)).ok_or("Disco non trovato")?;
        let src = kf::get(k).ok_or("Cartella non trovata")?;
        if spazio_core::onedrive::root_of(&src, &spazio_core::onedrive::roots()).is_some() {
            return Err("È sotto il backup di OneDrive: per spostarla usa le impostazioni di OneDrive.".to_string());
        }
        let total = spazio_core::mover::total_size(&src);
        kf::check(&src, total, Path::new(&d.path), d.free, d.kind, d.media)?;
        let current = k.label().to_string();
        let (mut done, mut last) = (0u64, Instant::now());
        kf::move_folder(k, Path::new(&d.path), &mut |n| {
            done += n;
            if last.elapsed() > Duration::from_millis(150) {
                last = Instant::now();
                let _ = app.emit("move-progress", MoveProgress { done, total, current: current.clone() });
            }
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    hist::freed_add(&app2, moved.bytes);
    Ok(moved)
}

/// Apre "Dove vengono salvati i nuovi contenuti" nelle Impostazioni di Windows.
#[tauri::command]
fn open_save_locations() -> Result<(), String> {
    std::process::Command::new("explorer").arg("ms-settings:savelocations").spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Cartelle di OneDrive (per mostrare il pulsante "Lascia solo online").
#[tauri::command]
fn onedrive_roots() -> Vec<String> {
    spazio_core::onedrive::roots().into_iter().map(|p| p.to_string_lossy().into_owned()).collect()
}

/// Tutte le misure per il piano "Mi servono N GB", raccolte in parallelo.
#[tauri::command]
async fn plan_data(drive: String, app: AppHandle) -> Result<PlanData, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<AppState>();
        let all = drives::list();
        let d = all.iter().find(|x| x.path.eq_ignore_ascii_case(&drive)).cloned().ok_or("Disco non trovato")?;
        let env = Env::from_system();
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let system_drive = d.path.to_lowercase().starts_with(&sys.to_lowercase());
        let root = d.path.clone();
        let ((caches, hidden), (hogs, (videos, progs))) = rayon::join(
            || {
                rayon::join(
                    || {
                        let targets: Vec<_> = cleaner::known_targets(&env)
                            .into_iter()
                            .filter(|t| t.locations.first().map(|l| on_drive(&l.dir, &root)).unwrap_or(false))
                            .collect();
                        let running = spazio_core::apps::running();
                        targets
                            .par_iter()
                            .map(|t| cleaner::CacheReport { running: cleaner::app_is_open(t, &running), ..cleaner::measure(t) })
                            .filter(|r| r.found && r.size > 0)
                            .collect::<Vec<_>>()
                    },
                    || system_drive.then(system::measure),
                )
            },
            || {
                rayon::join(
                    || if system_drive { spazio_core::hogs::measure(&env) } else { vec![] },
                    || {
                        rayon::join(
                            || video_move(&root, &all),
                            || spazio_core::programs::list(env.windir.as_deref()),
                        )
                    },
                )
            },
        );
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|x| x.as_secs()).unwrap_or(0);
        let unused: Vec<_> = progs
            .iter()
            .filter(|p| p.last_used > 0 && now.saturating_sub(p.last_used) > 180 * 86_400 && on_drive(Path::new(&p.drive), &root))
            .collect();
        let onedrive = onedrive_plan(&root, &state);
        Ok(PlanData {
            onedrive,
            recycle_bytes: system::recycle_bytes_on(&d.path),
            is_admin: system::is_admin(),
            system_drive,
            caches,
            hidden,
            hogs,
            videos,
            unused_programs: unused.len() as u64,
            unused_programs_bytes: unused.iter().map(|p| p.size).sum(),
            drive: d,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Proposta di spostare il contenuto della cartella Video su un altro disco.
fn video_move(root: &str, all: &[drives::Drive]) -> Option<VideoMove> {
    let folder = spazio_core::folders::videos()?;
    if !on_drive(&folder, root) {
        return None;
    }
    let tree = scan::scan(&folder, &scan::Progress::default());
    let movable: Vec<&scan::Node> = tree.children.iter().filter(|c| c.cloud_bytes == 0 && c.on_disk > 0).collect();
    let bytes: u64 = movable.iter().map(|c| c.on_disk).sum();
    if bytes < 500_000_000 {
        return None;
    }
    let dest = all
        .iter()
        .filter(|x| !x.path.eq_ignore_ascii_case(root) && (x.kind == "fixed" || x.kind == "removable") && x.free > bytes + bytes / 10)
        .max_by_key(|x| x.free)?;
    Some(VideoMove {
        paths: movable.iter().map(|c| folder.join(&*c.name).to_string_lossy().into_owned()).collect(),
        folder: folder.to_string_lossy().into_owned(),
        bytes,
        dest: format!("{}Spostati da SpazioLibero\\Video", dest.path),
        dest_label: format!("{} ({})", if dest.label.is_empty() { "Disco" } else { &dest.label }, dest.path.trim_end_matches('\\')),
        dest_free: dest.free,
    })
}

/// Mangia-spazio noti di Windows: misure, semaforo e azioni ufficiali.
#[tauri::command]
async fn windows_hogs() -> Vec<spazio_core::hogs::Hog> {
    tauri::async_runtime::spawn_blocking(|| spazio_core::hogs::measure(&Env::from_system())).await.unwrap_or_default()
}

/// Esegue un'azione sui mangia-spazio (l'interfaccia ha già chiesto conferma).
#[tauri::command]
async fn run_hog_action(id: String, app: AppHandle) -> Result<String, String> {
    let label = match id.as_str() {
        "clean_cbs" => "Registri vecchi di Windows Update",
        "clean_nvidia" => "Vecchi installer NVIDIA",
        _ => "Mangia-spazio di Windows",
    };
    let done = tauri::async_runtime::spawn_blocking(move || spazio_core::hogs::run(&id, &Env::from_system()))
        .await
        .map_err(|e| e.to_string())??;
    hist::journal_add(&app, &done.trashed, label);
    Ok(done.message)
}

#[tauri::command]
async fn hidden_space() -> system::HiddenSpace {
    system::measure()
}
fn bin_bytes() -> u64 {
    drives::list().iter().map(|d| system::recycle_bytes_on(&d.path)).sum()
}
fn hiberfil_bytes() -> u64 {
    let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    std::fs::metadata(format!("{sys}\\hiberfil.sys")).map(|m| m.len()).unwrap_or(0)
}
#[tauri::command]
async fn empty_recycle_bin(app: AppHandle) -> Result<(), String> {
    let before = bin_bytes();
    system::empty_recycle_bin()?;
    hist::freed_add(&app, before.saturating_sub(bin_bytes()));
    Ok(())
}
#[tauri::command]
async fn disable_hibernation(app: AppHandle) -> Result<(), String> {
    let before = hiberfil_bytes();
    system::disable_hibernation()?;
    hist::freed_add(&app, before.saturating_sub(hiberfil_bytes()));
    Ok(())
}
/// Riduce il file di ibernazione invece di spegnerlo (l'avvio rapido resta).
#[tauri::command]
async fn reduce_hibernation(app: AppHandle) -> Result<(), String> {
    let before = hiberfil_bytes();
    system::reduce_hibernation()?;
    hist::freed_add(&app, before.saturating_sub(hiberfil_bytes()));
    Ok(())
}
/// Limita lo spazio dei punti di ripristino al 5% del disco. Restituisce il limite riletto.
#[tauri::command]
async fn limit_restore_space(app: AppHandle) -> Result<Option<u64>, String> {
    let before = system::measure().restore_bytes.unwrap_or(0);
    let r = system::limit_restore_space()?;
    hist::freed_add(&app, before.saturating_sub(system::measure().restore_bytes.unwrap_or(before)));
    Ok(r)
}
#[tauri::command]
async fn delete_old_restore_points(app: AppHandle) -> Result<u64, String> {
    let before = system::measure().restore_bytes.unwrap_or(0);
    let n = system::delete_old_restore_points()?;
    hist::freed_add(&app, before.saturating_sub(system::measure().restore_bytes.unwrap_or(before)));
    Ok(n)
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
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            tray::show_main(app);
            // «Analizza con SpazioLibero» con il programma già aperto
            if let Some(p) = spazio_core::shellmenu::path_from_args(args) {
                let _ = app.emit("analizza", p);
            }
        }));
    }
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState { start_path: Mutex::new(spazio_core::shellmenu::path_from_args(std::env::args())), ..Default::default() })
        .on_window_event(|window, event| {
            // Chiudendo la finestra resta l'icona vicino all'orologio (se l'utente lo vuole).
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                use tauri::Manager;
                let app = window.app_handle();
                let mut s = auto::load(app);
                if window.label() == "main" && s.tray_on_close && app.tray_by_id("main").is_some() {
                    api.prevent_close();
                    let _ = window.hide();
                    if !s.tray_hint_shown {
                        s.tray_hint_shown = true;
                        let _ = auto::save(app, &s);
                        auto::notify(
                            app,
                            "SpazioLibero è ancora qui",
                            "Lo trovi vicino all'orologio. Per chiuderlo del tutto: tasto destro sull'icona › Esci.",
                        );
                    }
                }
            }
        })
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
            // annota lo spazio libero di oggi (per la previsione "disco pieno tra...")
            let h = app.handle().clone();
            std::thread::spawn(move || {
                hist::record_samples(&h);
                hist::purge_expired(&h); // Annulla per 7 giorni: scaduti
            });
            let s = auto::load(app.handle());
            apply_explorer_menu(s.explorer_menu);
            if let Err(e) = tray::build(app.handle()) {
                eprintln!("icona vicino all'orologio non disponibile: {e}");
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
            dir_growth,
            search_files,
            forecasts,
            move_items,
            recycle_list,
            recycle_restore,
            recycle_purge,
            advise,
            cache_report,
            clean_caches,
            app_media,
            open_app_folder,
            suggestions,
            move_to_trash,
            list_programs,
            media_folders,
            find_photos,
            hidden_space,
            windows_hogs,
            run_hog_action,
            plan_data,
            onedrive_free,
            onedrive_roots,
            known_folders,
            move_known_folder,
            open_save_locations,
            empty_recycle_bin,
            disable_hibernation,
            delete_old_restore_points,
            reduce_hibernation,
            limit_restore_space,
            is_admin,
            relaunch_as_admin,
            uninstall_program,
            list_games,
            compress_estimate,
            compress_folder,
            compressed_folders,
            freed_total,
            weekly_summary,
            archive_candidates,
            archive_run,
            catalog_search,
            catalog_open,
            folder_dupes,
            trash_dup_copy,
            take_start_path,
            disk_health,
            open_game_launcher,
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
