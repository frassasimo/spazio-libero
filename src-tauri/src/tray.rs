//! Icona vicino all'orologio: spazio libero di ogni disco, avvisi e scorciatoie.
//! Chiudendo la finestra SpazioLibero resta qui (si può spegnere nelle Impostazioni).

use spazio_core::drives;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

const ID: &str = "main";

fn human(b: u64) -> String {
    spazio_core::suggest::human(b)
}

/// Righe dei dischi: "C: 31 GB liberi su 512 GB" (con ⚠️ se oltre la soglia di avviso).
fn drive_lines(warn_percent: u8) -> Vec<String> {
    drives::list()
        .iter()
        .filter(|d| (d.kind == "fixed" || d.kind == "removable") && d.total > 0)
        .map(|d| {
            let used = (d.total - d.free) as f64 / d.total as f64 * 100.0;
            let warn = if used >= warn_percent as f64 { "⚠️ " } else { "" };
            format!("{warn}{} {} liberi su {}", d.path.trim_end_matches('\\'), human(d.free), human(d.total))
        })
        .collect()
}

fn menu(app: &AppHandle, lines: &[String]) -> tauri::Result<Menu<tauri::Wry>> {
    let m = Menu::new(app)?;
    for (i, l) in lines.iter().enumerate() {
        m.append(&MenuItem::with_id(app, format!("d{i}"), l, false, None::<&str>)?)?;
    }
    if !lines.is_empty() {
        m.append(&PredefinedMenuItem::separator(app)?)?;
    }
    m.append(&MenuItem::with_id(app, "open", "Apri SpazioLibero", true, None::<&str>)?)?;
    m.append(&MenuItem::with_id(app, "piano", "🎯 Fai spazio", true, None::<&str>)?)?;
    m.append(&MenuItem::with_id(app, "pulizia", "🧹 Pulisci file inutili", true, None::<&str>)?)?;
    m.append(&PredefinedMenuItem::separator(app)?)?;
    m.append(&MenuItem::with_id(app, "quit", "Esci", true, None::<&str>)?)?;
    Ok(m)
}

/// Il suggerimento al passaggio del mouse (Windows tiene al massimo 127 caratteri).
fn tooltip(lines: &[String]) -> String {
    let mut t = String::from("SpazioLibero");
    for l in lines {
        let l = l.replace(" liberi su ", " liberi / ");
        if t.chars().count() + l.chars().count() + 1 > 127 {
            break;
        }
        t.push('\n');
        t.push_str(&l);
    }
    t
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let lines = drive_lines(crate::auto::load(app).warn_percent);
    let mut b = TrayIconBuilder::with_id(ID)
        .tooltip(tooltip(&lines))
        .menu(&menu(app, &lines)?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "quit" => app.exit(0),
            "open" => show_main(app),
            tab @ ("piano" | "pulizia") => {
                show_main(app);
                let _ = app.emit("vai", tab);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    // Aggiorna i numeri ogni 5 minuti.
    let h = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(300));
        refresh(&h);
    });
    Ok(())
}

pub fn refresh(app: &AppHandle) {
    let lines = drive_lines(crate::auto::load(app).warn_percent);
    if let Some(t) = app.tray_by_id(ID) {
        let _ = t.set_tooltip(Some(tooltip(&lines)));
        if let Ok(m) = menu(app, &lines) {
            let _ = t.set_menu(Some(m));
        }
    }
}
