//! Pulizia cache: un elenco fisso di cartelle note e sicure.
//! Si misura sempre prima; si elimina solo il CONTENUTO di quelle cartelle,
//! mai la cartella stessa, e i file in uso vengono saltati.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

use crate::safety::{Env, is_under};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Safety {
    /// Verde: si ricrea da solo, nessun effetto collaterale.
    Safe,
    /// Giallo: sicuro, ma con un effetto visibile (es. login, download più lenti).
    Caution,
}

/// Un posto da pulire: tutta la cartella, oppure solo i file con un certo
/// prefisso e suffisso (es. thumbcache_*.db).
#[derive(Debug, Clone)]
pub struct Location {
    pub dir: PathBuf,
    pub pattern: Option<(&'static str, &'static str)>,
}

#[derive(Debug, Clone)]
pub struct CacheTarget {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub safety: Safety,
    pub needs_admin: bool,
    /// Programma che deve essere chiuso per pulire bene, se c'è.
    pub close_app: Option<&'static str>,
    pub locations: Vec<Location>,
}

fn whole(dir: PathBuf) -> Location {
    Location { dir, pattern: None }
}

/// Cartelle dei profili di un browser Chromium ("Default", "Profile 1", ...).
fn chromium_profiles(user_data: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(user_data) else { return vec![] };
    rd.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            n == "Default" || n.starts_with("Profile ") || n == "Guest Profile"
        })
        .collect()
}

fn chromium_caches(user_data: &Path) -> Vec<Location> {
    let mut out = Vec::new();
    for p in chromium_profiles(user_data) {
        for sub in ["Cache", "Code Cache", "GPUCache", "Service Worker\\CacheStorage"] {
            out.push(whole(p.join(sub)));
        }
    }
    out.push(whole(user_data.join("ShaderCache")));
    out.push(whole(user_data.join("GrShaderCache")));
    out
}

/// Elenco delle cache conosciute su questo computer.
pub fn known_targets(env: &Env) -> Vec<CacheTarget> {
    let mut t = Vec::new();
    let windir = env.windir.clone();
    let local = env.local_appdata.clone();

    if let Some(temp) = &env.temp {
        t.push(CacheTarget {
            id: "user_temp",
            name: "File temporanei dell'utente",
            description: "File lasciati dai programmi nella cartella Temp.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: None,
            locations: vec![whole(temp.clone())],
        });
    }
    if let Some(w) = &windir {
        t.push(CacheTarget {
            id: "windows_temp",
            name: "File temporanei di Windows",
            description: "Cartella Temp di sistema.",
            safety: Safety::Safe,
            needs_admin: true,
            close_app: None,
            locations: vec![whole(w.join("Temp"))],
        });
        t.push(CacheTarget {
            id: "windows_update",
            name: "Download di Windows Update",
            description: "Aggiornamenti già installati. Windows li riscarica se servono.",
            safety: Safety::Caution,
            needs_admin: true,
            close_app: None,
            locations: vec![whole(w.join("SoftwareDistribution").join("Download"))],
        });
        t.push(CacheTarget {
            id: "delivery_optimization",
            name: "Ottimizzazione recapito",
            description: "Copie di aggiornamenti condivise con altri PC.",
            safety: Safety::Safe,
            needs_admin: true,
            close_app: None,
            locations: vec![whole(w.join(
                "ServiceProfiles\\NetworkService\\AppData\\Local\\Microsoft\\Windows\\DeliveryOptimization\\Cache",
            ))],
        });
        t.push(CacheTarget {
            id: "minidump",
            name: "Rapporti di arresto anomalo di sistema",
            description: "File creati quando Windows si blocca (schermata blu).",
            safety: Safety::Safe,
            needs_admin: true,
            close_app: None,
            locations: vec![whole(w.join("Minidump")), Location { dir: w.clone(), pattern: Some(("MEMORY", ".DMP")) }],
        });
    }
    if let Some(pd) = &env.program_data {
        t.push(CacheTarget {
            id: "wer",
            name: "Segnalazione errori Windows",
            description: "Rapporti sugli errori dei programmi.",
            safety: Safety::Safe,
            needs_admin: true,
            close_app: None,
            locations: vec![
                whole(pd.join("Microsoft\\Windows\\WER\\ReportArchive")),
                whole(pd.join("Microsoft\\Windows\\WER\\ReportQueue")),
            ],
        });
    }
    if let Some(l) = &local {
        t.push(CacheTarget {
            id: "thumbnails",
            name: "Cache delle miniature",
            description: "Anteprime delle immagini in Esplora file. Si ricreano da sole.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: None,
            locations: vec![Location {
                dir: l.join("Microsoft\\Windows\\Explorer"),
                pattern: Some(("thumbcache_", ".db")),
            }],
        });
        t.push(CacheTarget {
            id: "crashdumps",
            name: "Rapporti di arresto dei programmi",
            description: "File creati quando un programma si chiude per errore.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: None,
            locations: vec![whole(l.join("CrashDumps"))],
        });
        t.push(CacheTarget {
            id: "chrome",
            name: "Cache di Google Chrome",
            description: "Pagine e immagini salvate per caricare i siti più in fretta. Password e cronologia restano.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: Some("Chrome"),
            locations: chromium_caches(&l.join("Google\\Chrome\\User Data")),
        });
        t.push(CacheTarget {
            id: "edge",
            name: "Cache di Microsoft Edge",
            description: "Pagine e immagini salvate per caricare i siti più in fretta. Password e cronologia restano.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: Some("Edge"),
            locations: chromium_caches(&l.join("Microsoft\\Edge\\User Data")),
        });
        t.push(CacheTarget {
            id: "brave",
            name: "Cache di Brave",
            description: "Pagine e immagini salvate. Password e cronologia restano.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: Some("Brave"),
            locations: chromium_caches(&l.join("BraveSoftware\\Brave-Browser\\User Data")),
        });
        let ff = l.join("Mozilla\\Firefox\\Profiles");
        let ff_locs = fs::read_dir(&ff)
            .map(|rd| rd.flatten().map(|e| whole(e.path().join("cache2"))).collect())
            .unwrap_or_default();
        t.push(CacheTarget {
            id: "firefox",
            name: "Cache di Firefox",
            description: "Pagine e immagini salvate. Password e cronologia restano.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: Some("Firefox"),
            locations: ff_locs,
        });
        // App di chat, musica e lavoro (Chromium/Electron: solo le cartelle di cache).
        let teams = l.join("Packages\\MSTeams_8wekyb3d8bbwe\\LocalCache\\Microsoft\\MSTeams\\EBWebView");
        let mut teams_locs = chromium_caches(&teams);
        if let Some(r) = &env.appdata {
            for sub in ["Cache", "Code Cache", "GPUCache", "Service Worker\\CacheStorage"] {
                teams_locs.push(whole(r.join("Microsoft\\Teams").join(sub))); // Teams classico
            }
        }
        t.push(CacheTarget {
            id: "teams",
            name: "Cache di Microsoft Teams",
            description: "Immagini e pagine salvate da Teams. Chat, file e accesso restano.",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: Some("Teams"),
            locations: teams_locs,
        });
        if let Some(r) = &env.appdata {
            t.push(CacheTarget {
                id: "discord",
                name: "Cache di Discord",
                description: "Immagini, video e pagine già viste. Messaggi e accesso restano.",
                safety: Safety::Safe,
                needs_admin: false,
                close_app: Some("Discord"),
                locations: ["Cache", "Code Cache", "GPUCache"].iter().map(|s| whole(r.join("discord").join(s))).collect(),
            });
            t.push(CacheTarget {
                id: "adobe_media",
                name: "Cache multimediale di Adobe",
                description: "Anteprime e audio preparati da Premiere Pro e After Effects. Si ricreano quando riapri i progetti.",
                safety: Safety::Caution,
                needs_admin: false,
                close_app: Some("Premiere Pro e After Effects"),
                locations: vec![
                    whole(r.join("Adobe\\Common\\Media Cache Files")),
                    whole(r.join("Adobe\\Common\\Media Cache")),
                ],
            });
        }
        t.push(CacheTarget {
            id: "spotify",
            name: "Cache di Spotify",
            description: "Brani già ascoltati, salvati per non riscaricarli. Le playlist scaricate per l'ascolto offline potrebbero doversi riscaricare.",
            safety: Safety::Caution,
            needs_admin: false,
            close_app: Some("Spotify"),
            locations: vec![
                whole(l.join("Spotify\\Data")),
                whole(l.join("Packages\\SpotifyAB.SpotifyMusic_zpdnekdrzrea0\\LocalCache\\Spotify\\Data")),
            ],
        });
        let mut steam_locs = vec![whole(l.join("Steam\\htmlcache"))];
        if let Some(steam) = steam_path() {
            steam_locs.push(whole(steam.join("steamapps\\shadercache")));
            steam_locs.push(whole(steam.join("appcache\\httpcache")));
        }
        t.push(CacheTarget {
            id: "steam",
            name: "Cache di Steam",
            description: "Pagine del negozio e dati grafici dei giochi (shader). I giochi restano; il primo avvio può essere un po' più lento.",
            safety: Safety::Caution,
            needs_admin: false,
            close_app: Some("Steam"),
            locations: steam_locs,
        });
        t.push(CacheTarget {
            id: "directx_shader",
            name: "Cache shader DirectX",
            description: "Dati grafici dei giochi. Si ricreano (il primo avvio può essere più lento).",
            safety: Safety::Caution,
            needs_admin: false,
            close_app: None,
            locations: vec![whole(l.join("D3DSCache")), whole(l.join("NVIDIA\\DXCache")), whole(l.join("AMD\\DxCache"))],
        });
        t.push(CacheTarget {
            id: "dev_caches",
            name: "Cache per programmatori (npm, pip)",
            description: "Pacchetti scaricati. Verranno riscaricati se servono.",
            safety: Safety::Caution,
            needs_admin: false,
            close_app: None,
            locations: vec![whole(l.join("npm-cache")), whole(l.join("pip\\Cache"))],
        });
    }
    t
}

/// Cartella di Steam, dal registro.
pub fn steam_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let k = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam").ok()?;
        let p: String = k.get_value("SteamPath").ok()?;
        Some(PathBuf::from(p.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Nomi dei programmi da controllare per la voce `close_app`.
pub fn processes_for(close_app: &str) -> &'static [&'static str] {
    match close_app {
        "Chrome" => &["chrome.exe"],
        "Edge" => &["msedge.exe"],
        "Brave" => &["brave.exe"],
        "Firefox" => &["firefox.exe"],
        "Teams" => &["ms-teams.exe", "teams.exe"],
        "Discord" => &["discord.exe"],
        "Spotify" => &["spotify.exe"],
        "Steam" => &["steam.exe", "steamwebhelper.exe"],
        "Premiere Pro e After Effects" => &["adobe premiere pro.exe", "afterfx.exe", "adobe media encoder.exe"],
        _ => &[],
    }
}

/// true se il programma da chiudere per questa voce è aperto.
pub fn app_is_open(target: &CacheTarget, running: &std::collections::HashSet<String>) -> bool {
    target.close_app.map(|a| processes_for(a).iter().any(|p| running.contains(*p))).unwrap_or(false)
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheReport {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub safety: Safety,
    pub needs_admin: bool,
    pub close_app: Option<&'static str>,
    pub size: u64,
    pub files: u64,
    pub found: bool,
    /// Il programma da chiudere è aperto in questo momento.
    pub running: bool,
}

fn matches(name: &str, pattern: Option<(&str, &str)>) -> bool {
    match pattern {
        None => true,
        Some((pre, suf)) => {
            let n = name.to_ascii_lowercase();
            n.starts_with(&pre.to_ascii_lowercase()) && n.ends_with(&suf.to_ascii_lowercase())
        }
    }
}

/// Elementi (file o cartelle) dentro `loc` che la pulizia toccherebbe.
fn entries(loc: &Location) -> Vec<(PathBuf, bool)> {
    let Ok(rd) = fs::read_dir(&loc.dir) else { return vec![] };
    rd.flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            let name = e.file_name().to_string_lossy().into_owned();
            if ft.is_symlink() {
                return None;
            }
            if loc.pattern.is_some() && !ft.is_file() {
                return None;
            }
            matches(&name, loc.pattern).then(|| (e.path(), ft.is_dir()))
        })
        .collect()
}

fn dir_size(p: &Path) -> (u64, u64) {
    let mut size = 0;
    let mut files = 0;
    let Ok(rd) = fs::read_dir(p) else { return (0, 0) };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let (s, f) = dir_size(&e.path());
            size += s;
            files += f;
        } else if let Ok(md) = e.metadata() {
            size += md.len();
            files += 1;
        }
    }
    (size, files)
}

/// Misura quanto spazio libererebbe la pulizia. Non elimina nulla.
pub fn measure(target: &CacheTarget) -> CacheReport {
    let mut size = 0;
    let mut files = 0;
    let mut found = false;
    for loc in &target.locations {
        if loc.dir.is_dir() {
            found = true;
        }
        for (p, is_dir) in entries(loc) {
            if is_dir {
                let (s, f) = dir_size(&p);
                size += s;
                files += f;
            } else if let Ok(md) = fs::metadata(&p) {
                size += md.len();
                files += 1;
            }
        }
    }
    CacheReport {
        id: target.id,
        name: target.name,
        description: target.description,
        safety: target.safety,
        needs_admin: target.needs_admin,
        close_app: target.close_app,
        size,
        files,
        found,
        running: false,
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CleanResult {
    pub id: String,
    /// Spazio liberato subito (eliminato per sempre).
    pub freed: u64,
    pub deleted_files: u64,
    /// File saltati perché in uso o senza permessi.
    pub skipped_files: u64,
    /// Spazio messo nel Cestino: si recupera per 7 giorni, si libera quando esce dal Cestino.
    pub in_bin: u64,
    /// Elementi messi nel Cestino (per il registro "Annulla per 7 giorni").
    #[serde(skip)]
    pub trashed: Vec<(PathBuf, u64)>,
    /// Non pulita perché questo programma è aperto.
    pub blocked: Option<String>,
}

/// Una cartella di cache deve essere abbastanza "profonda" da non poter mai
/// essere la radice di un disco o la cartella utente.
fn location_is_sane(loc: &Location) -> bool {
    use std::path::Component;
    let depth = loc.dir.components().filter(|c| matches!(c, Component::Normal(_))).count();
    loc.dir.is_absolute() && depth >= 2
}

/// Pulisce il contenuto delle cartelle di cache.
/// Le voci verdi si eliminano subito (si ricreano da sole); le gialle vanno nel
/// Cestino, così per 7 giorni si possono rimettere a posto.
pub fn clean(target: &CacheTarget) -> CleanResult {
    clean_with(target, target.safety == Safety::Caution)
}

/// Come `clean`, scegliendo se usare il Cestino. Se un elemento non si può
/// mettere nel Cestino (alcune cartelle di sistema), si elimina come prima.
/// Lavora solo dentro le cartelle dell'elenco: nient'altro può essere toccato.
pub fn clean_with(target: &CacheTarget, use_bin: bool) -> CleanResult {
    let mut r = CleanResult { id: target.id.to_string(), ..Default::default() };
    for loc in &target.locations {
        if !location_is_sane(loc) {
            continue;
        }
        for (p, is_dir) in entries(loc) {
            if !is_under(&p, &loc.dir) {
                continue;
            }
            if use_bin {
                let size = if is_dir { dir_size(&p).0 } else { fs::metadata(&p).map(|m| m.len()).unwrap_or(0) };
                if trash::delete(&p).is_ok() {
                    r.in_bin += size;
                    r.trashed.push((p, size));
                    continue;
                }
            }
            if is_dir {
                remove_tree(&p, &mut r);
            } else {
                remove_file(&p, &mut r);
            }
        }
    }
    r
}

fn remove_file(p: &Path, r: &mut CleanResult) {
    let size = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    match fs::remove_file(p) {
        Ok(()) => {
            r.freed += size;
            r.deleted_files += 1;
        }
        Err(_) => r.skipped_files += 1,
    }
}

/// Elimina file per file, così un file in uso non blocca il resto.
fn remove_tree(dir: &Path, r: &mut CleanResult) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                // Rimuove solo il collegamento, mai la destinazione.
                let _ = fs::remove_file(e.path()).or_else(|_| fs::remove_dir(e.path()));
            } else if ft.is_dir() {
                remove_tree(&e.path(), r);
            } else {
                remove_file(&e.path(), r);
            }
        }
    }
    let _ = fs::remove_dir(dir); // riesce solo se è rimasta vuota
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(dir: PathBuf, pattern: Option<(&'static str, &'static str)>) -> CacheTarget {
        CacheTarget {
            id: "t",
            name: "t",
            description: "",
            safety: Safety::Safe,
            needs_admin: false,
            close_app: None,
            locations: vec![Location { dir, pattern }],
        }
    }

    #[test]
    fn measure_then_clean_contents_only() {
        let t = tempfile::tempdir().unwrap();
        let cache = t.path().join("app").join("Cache");
        fs::create_dir_all(cache.join("sub")).unwrap();
        fs::write(cache.join("a.bin"), vec![0u8; 100]).unwrap();
        fs::write(cache.join("sub/b.bin"), vec![0u8; 50]).unwrap();
        let outside = t.path().join("app").join("keep.txt");
        fs::write(&outside, "keep").unwrap();

        let tg = target(cache.clone(), None);
        let m = measure(&tg);
        assert_eq!((m.size, m.files, m.found), (150, 2, true));

        let r = clean(&tg);
        assert_eq!((r.freed, r.deleted_files), (150, 2));
        assert!(cache.is_dir(), "la cartella di cache resta");
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
        assert!(outside.exists(), "i file fuori non si toccano");
    }

    #[test]
    fn pattern_only_matching_files() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("x").join("Explorer");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("thumbcache_256.db"), vec![0u8; 10]).unwrap();
        fs::write(d.join("iconcache_16.db"), vec![0u8; 10]).unwrap();
        let tg = target(d.clone(), Some(("thumbcache_", ".db")));
        assert_eq!(measure(&tg).size, 10);
        clean(&tg);
        assert!(!d.join("thumbcache_256.db").exists());
        assert!(d.join("iconcache_16.db").exists());
    }

    #[test]
    fn missing_folder_is_not_found() {
        let tg = target("/non/esiste/davvero".into(), None);
        let m = measure(&tg);
        assert!(!m.found);
        assert_eq!(m.size, 0);
    }

    #[test]
    fn refuses_shallow_locations() {
        assert!(!location_is_sane(&Location { dir: crate::abs("/"), pattern: None }));
        assert!(!location_is_sane(&Location { dir: crate::abs("/tmp"), pattern: None }));
        assert!(location_is_sane(&Location { dir: crate::abs("/a/b"), pattern: None }));
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlink_out_of_cache() {
        let t = tempfile::tempdir().unwrap();
        let cache = t.path().join("a").join("Cache");
        let precious = t.path().join("precious");
        fs::create_dir_all(&cache).unwrap();
        fs::create_dir_all(&precious).unwrap();
        fs::write(precious.join("foto.jpg"), "x").unwrap();
        fs::create_dir_all(cache.join("d")).unwrap();
        std::os::unix::fs::symlink(&precious, cache.join("d").join("link")).unwrap();
        clean(&target(cache, None));
        assert!(precious.join("foto.jpg").exists());
    }
}
