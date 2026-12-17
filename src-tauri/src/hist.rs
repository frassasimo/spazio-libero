//! Storico salvato su disco (storico.json, accanto a impostazioni.json):
//! spazio libero dei dischi nel tempo e riassunti delle analisi.

use spazio_core::history::{self, Forecast, History, Sample, Snapshot};
use spazio_core::{drives, scan};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

static LOCK: Mutex<()> = Mutex::new(());

/// Cartelle da 100 MB in su, fino a 5 livelli: pochi KB per analisi.
const SNAP_MIN: u64 = 100_000_000;
const SNAP_DEPTH: usize = 5;

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn path(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("storico.json"))
}

fn load(app: &AppHandle) -> History {
    path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save(app: &AppHandle, h: &History) {
    if let Some(p) = path(app) {
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_string(h).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

/// Modifica lo storico in modo sicuro (una scrittura alla volta).
fn update<T>(app: &AppHandle, f: impl FnOnce(&mut History) -> T) -> T {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = load(app);
    let out = f(&mut h);
    save(app, &h);
    out
}

/// Annota lo spazio libero di ogni disco interno ed esterno.
pub fn record_samples(app: &AppHandle) {
    let t = now();
    let list = drives::list();
    update(app, |h| {
        for d in list.iter().filter(|d| (d.kind == "fixed" || d.kind == "removable") && d.total > 0) {
            h.add_sample(Sample { t, drive: d.path.clone(), free: d.free, total: d.total });
        }
    });
}

/// Dopo un'analisi: salva il riassunto e restituisce quello con cui confrontare.
pub fn after_scan(app: &AppHandle, root: &Path, tree: &scan::Node) -> Option<Snapshot> {
    let t = now();
    let snap = history::snapshot_of(tree, t, SNAP_MIN, SNAP_DEPTH);
    let root_s = root.to_string_lossy().into_owned();
    update(app, |h| {
        let base = h.baseline(&root_s, t).cloned();
        h.add_snapshot(&root_s, snap);
        base
    })
}

/// Previsioni per i dischi collegati (annota prima lo spazio di adesso).
pub fn forecasts(app: &AppHandle) -> Vec<Forecast> {
    record_samples(app);
    let h = {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load(app)
    };
    let t = now();
    drives::list().iter().filter_map(|d| history::forecast(&h.samples, &d.path, t)).collect()
}

/// Riassunto della settimana: "C: è cresciuto di 3 GB, quasi tutto in Download".
pub fn weekly(app: &AppHandle) -> Vec<String> {
    let h = {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load(app)
    };
    history::weekly_summary(&h, now())
}

/// Dischi da avvisare ("pieno tra meno di 2 settimane"), al massimo una volta a settimana.
pub fn due_notices(app: &AppHandle) -> Vec<Forecast> {
    let list: Vec<Forecast> = forecasts(app).into_iter().filter(|f| f.days_left.map(|d| d <= 14.0).unwrap_or(false)).collect();
    let t = now();
    update(app, |h| {
        list.into_iter()
            .filter(|f| {
                let k = f.drive.to_lowercase();
                let last = h.forecast_notice.get(&k).copied().unwrap_or(0);
                let due = t.saturating_sub(last) >= 7 * 86_400;
                if due {
                    h.forecast_notice.insert(k, t);
                }
                due
            })
            .collect()
    })
}

/// "Tra circa 3 settimane", "tra circa 5 giorni".
pub fn when(days: f64) -> String {
    let d = days.round().max(1.0) as u64;
    if d < 14 {
        format!("tra circa {d} {}", if d == 1 { "giorno" } else { "giorni" })
    } else if d < 60 {
        format!("tra circa {} settimane", (days / 7.0).round() as u64)
    } else {
        format!("tra circa {} mesi", (days / 30.0).round() as u64)
    }
}

// ---------- "Annulla per 7 giorni" ----------

fn journal_path(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?;
    Some(dir.join("annullabili.json"))
}

/// Annota cosa SpazioLibero ha messo nel Cestino.
pub fn journal_add(app: &AppHandle, items: &[(PathBuf, u64)], label: &str) {
    if let Some(p) = journal_path(app) {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        spazio_core::undo::add(&p, items, label, now());
    }
}

pub fn journal(app: &AppHandle) -> Vec<spazio_core::undo::Entry> {
    journal_path(app).map(|p| spazio_core::undo::load(&p)).unwrap_or_default()
}

/// Toglie dal Cestino quello che SpazioLibero ci ha messo più di 7 giorni fa.
/// Restituisce lo spazio liberato.
pub fn purge_expired(app: &AppHandle) -> u64 {
    let Some(p) = journal_path(app) else { return 0 };
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let list = spazio_core::undo::load(&p);
    if list.is_empty() {
        return 0;
    }
    let bin = spazio_core::recycle::list_in(&spazio_core::recycle::user_bins());
    let (ids, keep) = spazio_core::undo::expire(&list, &bin, now());
    let freed = ids.iter().filter_map(|id| spazio_core::recycle::purge(id).ok()).sum();
    spazio_core::undo::save(&p, &keep);
    drop(_g);
    freed_add(app, freed);
    freed
}

// ---------- Cartelle compresse (idea 13) ----------

fn compress_path(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("compressi.json"))
}

pub fn compressed(app: &AppHandle) -> Vec<spazio_core::compress::Entry> {
    compress_path(app).map(|p| spazio_core::compress::load(&p)).unwrap_or_default()
}

/// Annota (true) o toglie (false) una cartella compressa da SpazioLibero.
pub fn compressed_set(app: &AppHandle, path: &str, on: bool) {
    let Some(p) = compress_path(app) else { return };
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut l = spazio_core::compress::load(&p);
    if on {
        spazio_core::compress::remember(&mut l, path, now());
    } else {
        spazio_core::compress::forget(&mut l, path);
    }
    spazio_core::compress::save(&p, &l);
}

/// Ricomprime le cartelle che un aggiornamento ha riempito di file nuovi non compressi.
/// Restituisce lo spazio recuperato.
pub fn recompress(app: &AppHandle) -> u64 {
    use spazio_core::compress;
    let mut freed = 0;
    for e in compressed(app) {
        let dir = Path::new(&e.path);
        if !dir.is_dir() {
            compressed_set(app, &e.path, false); // gioco disinstallato
            continue;
        }
        let before = compress::status(dir);
        if before.plain < compress::RECOMPRESS_MIN || compress::has_direct_storage(dir) {
            continue;
        }
        if compress::compress(dir).is_ok() {
            freed += before.on_disk.saturating_sub(compress::status(dir).on_disk);
            compressed_set(app, &e.path, true);
        }
    }
    freed
}

// ---------- Contatore "Hai liberato X GB" (idea 14) ----------

#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
pub struct Freed {
    pub total: u64,
    /// Da quando conto (primo avvio con questa funzione).
    pub since: u64,
}

fn freed_path(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("liberato.json"))
}

pub fn freed(app: &AppHandle) -> Freed {
    let mut f: Freed = freed_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if f.since == 0 {
        f.since = now();
        if let Some(p) = freed_path(app) {
            let _ = std::fs::write(p, serde_json::to_string(&f).unwrap_or_default());
        }
    }
    f
}

/// Aggiunge al contatore lo spazio liberato davvero (non quello messo nel Cestino:
/// quello si conta quando il Cestino si svuota).
pub fn freed_add(app: &AppHandle, bytes: u64) {
    if bytes == 0 {
        return;
    }
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut f = freed(app);
    f.total += bytes;
    if let Some(p) = freed_path(app) {
        let _ = std::fs::write(p, serde_json::to_string(&f).unwrap_or_default());
    }
}

// ---------- Catalogo dell'archivio (idea 18) ----------

pub fn catalog_dir(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?.join("catalogo");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

pub fn catalog(app: &AppHandle) -> Vec<spazio_core::archive::Entry> {
    catalog_dir(app).map(|d| spazio_core::archive::load(&d.join("catalogo.json"))).unwrap_or_default()
}

pub fn catalog_add(app: &AppHandle, items: Vec<spazio_core::archive::Entry>) {
    let Some(d) = catalog_dir(app) else { return };
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = d.join("catalogo.json");
    let mut list = spazio_core::archive::load(&f);
    for it in items {
        list.retain(|e| !(e.disk_serial == it.disk_serial && e.dest.eq_ignore_ascii_case(&it.dest)));
        list.push(it);
    }
    spazio_core::archive::save(&f, &list);
}
