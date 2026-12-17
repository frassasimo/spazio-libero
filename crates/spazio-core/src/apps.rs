//! Programmi aperti e cartelle "pesanti" delle app che non sono cache
//! (foto e video ricevuti in WhatsApp e Telegram, cache di Google Drive):
//! qui SpazioLibero misura e spiega, ma non cancella mai niente da solo.

use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;

use crate::safety::Env;

/// Nomi (minuscoli) dei programmi aperti, es. "chrome.exe".
pub fn running() -> HashSet<String> {
    #[cfg(windows)]
    {
        // Elenco dei processi letto direttamente da Windows (niente tasklist nascosto).
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        };
        let mut out = HashSet::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
                if !name.is_empty() {
                    out.insert(name);
                }
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        out
    }
    #[cfg(not(windows))]
    {
        HashSet::new()
    }
}

/// Legge l'uscita di `tasklist /FO CSV /NH`: il primo campo è il nome del programma.
pub fn parse_tasklist(out: &str) -> HashSet<String> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix('"')?.split('"').next().map(|n| n.to_lowercase()))
        .filter(|n| !n.is_empty())
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct AppMedia {
    pub id: &'static str,
    pub name: &'static str,
    pub path: String,
    pub size: u64,
    /// Come liberare spazio in modo sicuro, dall'app stessa.
    pub how: &'static str,
}

fn candidates(env: &Env) -> Vec<(&'static str, &'static str, PathBuf, &'static str)> {
    let mut v = Vec::new();
    if let Some(l) = &env.local_appdata {
        v.push((
            "whatsapp",
            "WhatsApp: foto, video e documenti ricevuti",
            l.join("Packages\\5319275A.WhatsAppDesktop_cv1g1gvanyjgm\\LocalState"),
            "Non sono cache: sono i file delle tue chat. In WhatsApp apri Impostazioni › Archiviazione per vedere le chat più pesanti ed eliminare i video che non ti servono.",
        ));
        v.push((
            "gdrive",
            "Google Drive: copie dei file sul PC",
            l.join("Google\\DriveFS"),
            "Copie locali dei file di Google Drive. Non cancellarle a mano: potresti perdere file non ancora caricati. In Google Drive scegli Impostazioni › «Trasmetti in streaming i file» per tenerli solo online.",
        ));
    }
    if let Some(r) = &env.appdata {
        v.push((
            "telegram_cache",
            "Telegram: cache di foto e video",
            r.join("Telegram Desktop\\tdata\\user_data"),
            "Cache delle chat. In Telegram apri Impostazioni › Avanzate › Gestisci archiviazione locale › Cancella tutto, e scegli un limite di spazio.",
        ));
    }
    if let Some(u) = &env.user_profile {
        v.push((
            "telegram_downloads",
            "Telegram: file scaricati",
            u.join("Downloads\\Telegram Desktop"),
            "File che hai salvato dalle chat di Telegram. Guardali e sposta nel Cestino quelli che non ti servono.",
        ));
    }
    v
}

/// Misura le cartelle delle app (solo quelle che esistono).
pub fn media(env: &Env) -> Vec<AppMedia> {
    use rayon::prelude::*;
    let mut out: Vec<AppMedia> = candidates(env)
        .into_par_iter()
        .filter(|c| c.2.is_dir())
        .map(|(id, name, path, how)| AppMedia { id, name, size: crate::mover::total_size(&path), path: path.to_string_lossy().into_owned(), how })
        .filter(|m| m.size > 0)
        .collect();
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

/// Percorso della cartella di un'app, solo per gli id conosciuti.
pub fn media_path(env: &Env, id: &str) -> Option<PathBuf> {
    candidates(env).into_iter().find(|c| c.0 == id).map(|c| c.2).filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tasklist() {
        let out = "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n\"Discord.exe\",\"1234\",\"Console\",\"1\",\"120.000 K\"\r\n";
        let r = parse_tasklist(out);
        assert!(r.contains("discord.exe"));
        assert!(r.contains("system idle process"));
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn measures_only_existing() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("Downloads\\Telegram Desktop".replace('\\', std::path::MAIN_SEPARATOR_STR));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("video.mp4"), vec![0u8; 1000]).unwrap();
        let env = Env { user_profile: Some(t.path().to_path_buf()), ..Default::default() };
        let m = media(&env);
        // su Linux il percorso con "\" è un nome unico: va bene solo su Windows
        if cfg!(windows) {
            assert_eq!(m.len(), 1);
            assert_eq!(m[0].size, 1000);
        }
        assert!(media_path(&env, "nessuno").is_none());
    }
}
