//! Pulizia automatica e avviso disco pieno.
//! Un'attività pianificata di Windows avvia "SpazioLibero.exe --auto" senza finestra:
//! pulisce solo le cache verdi che non richiedono di chiudere programmi,
//! controlla lo spazio dei dischi e manda una notifica.

use serde::{Deserialize, Serialize};
use spazio_core::{cleaner, drives, safety::Env};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

const TASK_NAME: &str = "SpazioLibero Pulizia automatica";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub auto_clean: bool,
    /// "daily", "weekly" o "monthly"
    pub frequency: String,
    pub warn_enabled: bool,
    /// Avvisa quando un disco è pieno oltre questa percentuale.
    pub warn_percent: u8,
    pub last_run: u64,
    pub last_freed: u64,
    /// Chiudendo la finestra resta l'icona vicino all'orologio.
    pub tray_on_close: bool,
    /// Il primo avviso "sono ancora qui" è già stato mostrato.
    pub tray_hint_shown: bool,
    /// Voce «Analizza con SpazioLibero» nel tasto destro di Esplora file.
    pub explorer_menu: bool,
    /// Dalla 0.8.1 la voce del tasto destro parte spenta: la 0.8 la accendeva da sola.
    pub menu_checked_081: bool,
    /// Bit manda un riassunto una volta a settimana.
    pub weekly_summary: bool,
    pub last_summary: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_clean: false,
            frequency: "weekly".into(),
            warn_enabled: true,
            warn_percent: 90,
            last_run: 0,
            last_freed: 0,
            tray_on_close: true,
            tray_hint_shown: false,
            explorer_menu: false,
            menu_checked_081: true,
            weekly_summary: true,
            last_summary: 0,
        }
    }
}

fn path(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("impostazioni.json"))
}

pub fn load(app: &AppHandle) -> Settings {
    let mut s: Settings = path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if !s.menu_checked_081 {
        // Chi arriva dalla 0.8: voce del tasto destro spenta, si riaccende dalle Impostazioni.
        s.explorer_menu = false;
        s.menu_checked_081 = true;
        let _ = save(app, &s);
    }
    s
}

pub(crate) fn save(app: &AppHandle, s: &Settings) -> Result<(), String> {
    let p = path(app).ok_or("Cartella impostazioni non disponibile")?;
    std::fs::write(p, serde_json::to_string_pretty(s).unwrap()).map_err(|e| e.to_string())
}

/// Le cache che la pulizia automatica può toccare senza disturbare.
fn auto_targets(env: &Env) -> Vec<cleaner::CacheTarget> {
    cleaner::known_targets(env)
        .into_iter()
        .filter(|t| t.safety == cleaner::Safety::Safe && !t.needs_admin && t.close_app.is_none())
        .collect()
}

/// Dischi interni ed esterni pieni oltre la soglia: (nome, percentuale, liberi).
fn full_drives(percent: u8) -> Vec<(String, f64, u64)> {
    drives::list()
        .into_iter()
        .filter(|d| (d.kind == "fixed" || d.kind == "removable") && d.total > 0)
        .filter_map(|d| {
            let p = (d.total - d.free) as f64 * 100.0 / d.total as f64;
            (p >= percent as f64).then(|| (d.path.trim_end_matches('\\').to_string(), p, d.free))
        })
        .collect()
}

pub(crate) fn notify(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app.notification().builder().title(title).body(body).show();
}

fn human(b: u64) -> String {
    spazio_core::suggest::human(b)
}

/// Esegue la pulizia automatica e il controllo dei dischi. Restituisce i byte liberati.
pub fn run_now(app: &AppHandle, notify_always: bool) -> u64 {
    let mut s = load(app);
    let env = Env::from_system();
    let freed: u64 = if s.auto_clean || notify_always {
        auto_targets(&env).iter().map(|t| cleaner::clean(t).freed).sum::<u64>()
            // giochi compressi che un aggiornamento ha "scompresso"
            + crate::hist::recompress(app)
    } else {
        0
    };
    s.last_run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    s.last_freed = freed;
    let _ = save(app, &s);
    crate::hist::freed_add(app, freed);

    if freed > 0 || notify_always {
        notify(app, "SpazioLibero", &format!("Pulizia automatica fatta: liberati {}.", human(freed)));
    }
    check_drives(app, &s);
    freed
}

/// Avvisi: disco oltre la soglia, oppure che si sta riempiendo in fretta (previsione).
fn check_drives(app: &AppHandle, s: &Settings) {
    crate::hist::purge_expired(app);
    crate::hist::record_samples(app);
    weekly_note(app);
    if !s.warn_enabled {
        return;
    }
    let full = full_drives(s.warn_percent);
    for (name, p, free) in &full {
        notify(
            app,
            &format!("Disco {name} quasi pieno"),
            &format!("È pieno al {p:.0}%: restano {} liberi. Apri SpazioLibero per fare spazio.", human(*free)),
        );
    }
    for f in crate::hist::due_notices(app) {
        let name = f.drive.trim_end_matches('\\').to_string();
        if full.iter().any(|(n, _, _)| *n == name) {
            continue; // già avvisato sopra
        }
        if let Some(days) = f.days_left {
            notify(
                app,
                &format!("Disco {name}: pieno {}", crate::hist::when(days)),
                &format!(
                    "Negli ultimi giorni si riempie di circa {} al giorno. È una stima: apri SpazioLibero per vedere cosa cresce.",
                    human(f.per_day as u64)
                ),
            );
        }
    }
}

#[cfg(windows)]
fn schedule(s: &Settings) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let run = |args: &[&str]| -> Result<(), String> {
        let out = std::process::Command::new("schtasks")
            .args(args)
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
    };
    let wanted = s.auto_clean || s.warn_enabled;
    if !wanted {
        let _ = run(&["/Delete", "/TN", TASK_NAME, "/F"]);
        return Ok(());
    }
    // Il controllo dello spazio gira ogni giorno; la pulizia segue la frequenza scelta
    // (decisa da --auto in base a last_run).
    let tr = format!("\"{}\" --auto", exe.display());
    run(&["/Create", "/F", "/TN", TASK_NAME, "/SC", "DAILY", "/ST", "12:00", "/TR", &tr])
}

#[cfg(not(windows))]
fn schedule(_s: &Settings) -> Result<(), String> {
    Ok(())
}

/// Riassunto settimanale di Bit come notifica (al massimo una volta ogni 7 giorni).
fn weekly_note(app: &AppHandle) {
    let mut s = load(app);
    let now = crate::hist::now();
    if !s.weekly_summary || now.saturating_sub(s.last_summary) < 7 * 86_400 {
        return;
    }
    let lines = crate::hist::weekly(app);
    if lines.is_empty() {
        return;
    }
    let mut text = lines.join(". ");
    text.push('.');
    if let Some(first) = text.get(..1) {
        text = first.to_uppercase() + &text[1..];
    }
    notify(app, "🤖 Bit: la tua settimana", &text);
    s.last_summary = now;
    let _ = save(app, &s);
}

/// Avvio pianificato (--auto): pulisce solo se è passato abbastanza tempo.
pub fn scheduled_run(app: &AppHandle) {
    let s = load(app);
    let days = match s.frequency.as_str() {
        "daily" => 1,
        "monthly" => 30,
        _ => 7,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let due = s.auto_clean && now.saturating_sub(s.last_run) + 3600 >= days * 86_400;
    if due {
        run_now(app, false);
    } else {
        check_drives(app, &s);
    }
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> Settings {
    load(&app)
}

#[tauri::command]
pub fn set_settings(app: AppHandle, settings: Settings) -> Result<Settings, String> {
    let mut s = settings;
    let old = load(&app);
    s.last_run = old.last_run;
    s.last_freed = old.last_freed;
    s.tray_hint_shown = old.tray_hint_shown;
    s.last_summary = old.last_summary;
    s.menu_checked_081 = true;
    s.warn_percent = s.warn_percent.clamp(50, 99);
    schedule(&s)?;
    save(&app, &s)?;
    crate::apply_explorer_menu(s.explorer_menu);
    crate::tray::refresh(&app);
    Ok(s)
}

#[tauri::command]
pub async fn auto_clean_now(app: AppHandle) -> u64 {
    run_now(&app, true)
}

/// Nomi delle cache incluse nella pulizia automatica (per mostrarle all'utente).
#[tauri::command]
pub fn auto_clean_targets() -> Vec<&'static str> {
    auto_targets(&Env::from_system()).iter().map(|t| t.name).collect()
}
