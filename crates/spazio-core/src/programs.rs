//! Programmi installati: li legge dal registro di Windows (le stesse voci di
//! "App installate" nelle Impostazioni) e avvia il loro disinstallatore ufficiale.

use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Serialize)]
pub struct Program {
    /// Identificativo interno (radice + chiave del registro).
    pub id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// Dimensione in byte (0 se sconosciuta).
    pub size: u64,
    /// Data di installazione, secondi dal 1970 (0 se sconosciuta).
    pub installed: u64,
    /// Ultimo avvio, dai file Prefetch di Windows (0 se sconosciuto: serve l'amministratore).
    pub last_used: u64,
    pub location: String,
    /// Disco dove è installato, es. "C:\\" (vuoto se sconosciuto).
    pub drive: String,
    pub can_uninstall: bool,
}

/// Lettera del disco da un percorso o da un comando ("\"D:\\Giochi\\unins.exe\" /S" -> "D:\\").
pub fn drive_of(text: &str) -> Option<String> {
    let b = text.as_bytes();
    (0..b.len().saturating_sub(2)).find_map(|i| {
        let ok = b[i].is_ascii_alphabetic() && b[i + 1] == b':' && b[i + 2] == b'\\'
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        ok.then(|| format!("{}:\\", (b[i] as char).to_ascii_uppercase()))
    })
}

/// "20240131" -> secondi dal 1970 a mezzanotte UTC.
pub fn parse_install_date(s: &str) -> u64 {
    let s = s.trim();
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    let (y, m, d): (i64, i64, i64) = (s[..4].parse().unwrap(), s[4..6].parse().unwrap(), s[6..].parse().unwrap());
    if !(1990..=2100).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return 0;
    }
    // giorni dal 1970 (algoritmo di Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    (days * 86400).max(0) as u64
}

/// Molti programmi MSI registrano "MsiExec.exe /I{GUID}", che apre la modifica:
/// per disinstallare serve /X.
pub fn fix_msi_command(cmd: &str) -> String {
    let lower = cmd.to_ascii_lowercase();
    if lower.contains("msiexec") {
        if let Some(pos) = lower.find("/i{").or_else(|| lower.find("/i {")) {
            let mut s = cmd.to_string();
            s.replace_range(pos..pos + 2, "/X");
            return s;
        }
    }
    cmd.to_string()
}

/// Nome del programma nel file Prefetch: "CHROME.EXE-1A2B3C4D.pf" -> "chrome.exe".
pub fn prefetch_exe(file_name: &str) -> Option<String> {
    let lower = file_name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".pf")?;
    let (exe, _hash) = stem.rsplit_once('-')?;
    exe.ends_with(".exe").then(|| exe.to_string())
}

fn mtime(p: &Path) -> u64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Ultimo avvio di ogni eseguibile, letto da C:\Windows\Prefetch.
pub fn prefetch_times(windir: &Path) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let Ok(rd) = std::fs::read_dir(windir.join("Prefetch")) else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(exe) = prefetch_exe(&name) {
            let t = mtime(&e.path());
            let v = out.entry(exe).or_insert(0);
            *v = (*v).max(t);
        }
    }
    out
}

/// Ultimo avvio tra gli .exe nella cartella del programma (e una sottocartella).
pub fn last_used_in(location: &Path, prefetch: &HashMap<String, u64>) -> u64 {
    if prefetch.is_empty() || location.as_os_str().is_empty() {
        return 0;
    }
    let mut best = 0;
    let mut visit = |dir: &Path| -> Vec<PathBuf> {
        let mut subdirs = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if n.ends_with(".exe") {
                    if n.starts_with("unins") || n.contains("uninstall") || n.contains("update") {
                        continue;
                    }
                    if let Some(t) = prefetch.get(&n) {
                        best = best.max(*t);
                    }
                } else if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    subdirs.push(e.path());
                }
            }
        }
        subdirs
    };
    for sub in visit(location) {
        visit(&sub);
    }
    best
}

#[cfg(windows)]
mod win {
    use super::*;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};

    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

    struct Raw {
        id: String,
        name: String,
        version: String,
        publisher: String,
        est_kb: u64,
        install_date: String,
        location: String,
        uninstall: Option<String>,
    }

    fn roots() -> Vec<(&'static str, RegKey, u32)> {
        vec![
            ("HKLM64", RegKey::predef(HKEY_LOCAL_MACHINE), KEY_WOW64_64KEY),
            ("HKLM32", RegKey::predef(HKEY_LOCAL_MACHINE), KEY_WOW64_32KEY),
            ("HKCU", RegKey::predef(HKEY_CURRENT_USER), 0),
        ]
    }

    fn read_all() -> Vec<Raw> {
        let mut out = Vec::new();
        for (tag, root, flag) in roots() {
            let Ok(un) = root.open_subkey_with_flags(UNINSTALL, KEY_READ | flag) else { continue };
            for sub in un.enum_keys().flatten() {
                let Ok(k) = un.open_subkey_with_flags(&sub, KEY_READ | flag) else { continue };
                let s = |n: &str| k.get_value::<String, _>(n).unwrap_or_default();
                let d = |n: &str| k.get_value::<u32, _>(n).unwrap_or(0);
                let name = s("DisplayName");
                if name.trim().is_empty() || d("SystemComponent") == 1 {
                    continue;
                }
                if !s("ParentKeyName").is_empty() {
                    continue; // aggiornamenti di un altro programma
                }
                let rt = s("ReleaseType").to_ascii_lowercase();
                if rt.contains("update") || rt.contains("hotfix") {
                    continue;
                }
                let un_s = s("UninstallString");
                out.push(Raw {
                    id: format!("{tag}\\{sub}"),
                    name: name.trim().to_string(),
                    version: s("DisplayVersion"),
                    publisher: s("Publisher"),
                    est_kb: d("EstimatedSize") as u64,
                    install_date: s("InstallDate"),
                    location: s("InstallLocation").trim().trim_matches('"').to_string(),
                    uninstall: (!un_s.trim().is_empty()).then_some(un_s),
                });
            }
        }
        out
    }

    pub fn list(windir: Option<&Path>) -> Vec<Program> {
        use rayon::prelude::*;
        let prefetch = windir.map(prefetch_times).unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        let raws: Vec<Raw> = read_all()
            .into_iter()
            .filter(|r| seen.insert((r.name.to_lowercase(), r.version.clone())))
            .collect();
        let mut v: Vec<Program> = raws
            .into_par_iter()
            .map(|r| {
                let loc = PathBuf::from(&r.location);
                let mut size = r.est_kb * 1024;
                if size == 0 && !r.location.is_empty() && loc.is_dir() && loc.components().count() > 2 {
                    size = crate::scan::scan(&loc, &crate::scan::Progress::default()).size;
                }
                let installed = match parse_install_date(&r.install_date) {
                    0 if loc.is_dir() => mtime(&loc),
                    t => t,
                };
                Program {
                    id: r.id,
                    name: r.name,
                    version: r.version,
                    publisher: r.publisher,
                    size,
                    installed,
                    last_used: last_used_in(&loc, &prefetch),
                    drive: drive_of(&r.location)
                        .or_else(|| r.uninstall.as_deref().and_then(drive_of))
                        .unwrap_or_default(),
                    location: r.location,
                    can_uninstall: r.uninstall.is_some(),
                }
            })
            .collect();
        v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        v
    }

    pub fn uninstall(id: &str) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let raw = read_all()
            .into_iter()
            .find(|r| r.id == id)
            .ok_or("Programma non trovato: forse è già stato disinstallato")?;
        let cmd = fix_msi_command(&raw.uninstall.ok_or("Questo programma non ha un disinstallatore")?);
        // Come fa Windows: esegue il comando registrato dal programma.
        // /S /C "..." toglie solo le virgolette esterne e lascia intatte le altre.
        std::process::Command::new("cmd")
            .raw_arg(format!("/S /C \"{cmd}\""))
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(|e| format!("Impossibile avviare il disinstallatore: {e}"))?;
        Ok(())
    }
}

#[cfg(windows)]
pub use win::{list, uninstall};

#[cfg(not(windows))]
pub fn list(_windir: Option<&Path>) -> Vec<Program> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn uninstall(_id: &str) -> Result<(), String> {
    Err("Disponibile solo su Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(parse_install_date("19700101"), 0);
        assert_eq!(parse_install_date("20240131"), 1706659200);
        assert_eq!(parse_install_date("2024-01-31"), 0);
        assert_eq!(parse_install_date(""), 0);
    }

    #[test]
    fn msi() {
        assert_eq!(fix_msi_command("MsiExec.exe /I{ABC}"), "MsiExec.exe /X{ABC}");
        assert_eq!(fix_msi_command("MsiExec.exe /X{ABC}"), "MsiExec.exe /X{ABC}");
        assert_eq!(fix_msi_command("\"C:\\a\\unins000.exe\""), "\"C:\\a\\unins000.exe\"");
    }

    #[test]
    fn drives_from_paths() {
        assert_eq!(drive_of("D:\\Giochi\\x").as_deref(), Some("D:\\"));
        assert_eq!(drive_of("\"e:\\a\\unins.exe\" /S").as_deref(), Some("E:\\"));
        assert_eq!(drive_of("MsiExec.exe /X{A}"), None);
    }

    #[test]
    fn prefetch_names() {
        assert_eq!(prefetch_exe("CHROME.EXE-1A2B3C4D.pf").as_deref(), Some("chrome.exe"));
        assert_eq!(prefetch_exe("MY-APP.EXE-0000.pf").as_deref(), Some("my-app.exe"));
        assert_eq!(prefetch_exe("Layout.ini"), None);
    }

    #[test]
    fn last_used_from_prefetch() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("bin")).unwrap();
        std::fs::write(t.path().join("App.exe"), "x").unwrap();
        std::fs::write(t.path().join("bin/helper.exe"), "x").unwrap();
        std::fs::write(t.path().join("unins000.exe"), "x").unwrap();
        let pf = HashMap::from([
            ("app.exe".to_string(), 100),
            ("helper.exe".to_string(), 300),
            ("unins000.exe".to_string(), 999),
        ]);
        assert_eq!(last_used_in(t.path(), &pf), 300);
    }
}
