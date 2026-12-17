//! Giochi installati con Steam ed Epic: nome, spazio, disco e ultima partita.
//! Legge solo i file di testo dei launcher. Per disinstallare o spostare si passa
//! sempre dal launcher, così salvataggi e aggiornamenti restano a posto.

use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct Game {
    /// "steam" o "epic".
    pub launcher: &'static str,
    /// appid di Steam o AppName di Epic.
    pub id: String,
    pub name: String,
    pub path: String,
    pub size: u64,
    /// Disco, es. "D:\\".
    pub drive: String,
    /// Ultima partita (secondi Unix), 0 se non si sa.
    pub last_played: u64,
    /// Da dove viene la data: "steam" (registrata dal launcher), "avvio" (ultimo avvio del .exe), "" se non si sa.
    pub played_source: &'static str,
    /// Cache degli shader del gioco (solo Steam).
    pub shader_bytes: u64,
}

// ---------- KeyValues (VDF) di Valve ----------

/// Valore di un file VDF: testo o gruppo di chiavi.
#[derive(Debug, Clone, PartialEq)]
pub enum Vdf {
    Str(String),
    Map(Vec<(String, Vdf)>),
}

impl Vdf {
    /// Cerca una chiave (senza distinguere maiuscole) dentro un gruppo.
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Map(m) => m.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn path(&self, keys: &[&str]) -> Option<&Vdf> {
        keys.iter().try_fold(self, |v, k| v.get(k))
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Vdf::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn entries(&self) -> &[(String, Vdf)] {
        match self {
            Vdf::Map(m) => m,
            _ => &[],
        }
    }
}

/// Legge un file VDF di testo (appmanifest, libraryfolders, localconfig).
pub fn parse_vdf(text: &str) -> Vdf {
    let mut tokens = Vec::new();
    let mut it = text.chars().peekable();
    while let Some(&c) = it.peek() {
        match c {
            '"' => {
                it.next();
                let mut s = String::new();
                while let Some(c) = it.next() {
                    match c {
                        '\\' => match it.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(o) => s.push(o),
                            None => {}
                        },
                        '"' => break,
                        o => s.push(o),
                    }
                }
                tokens.push(Some(s));
            }
            '{' => {
                it.next();
                tokens.push(None);
            }
            '}' => {
                it.next();
                tokens.push(Some("\u{0}}".into()));
            }
            '/' => {
                // commento fino a fine riga
                while let Some(c) = it.next() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            _ => {
                it.next();
            }
        }
    }
    fn group(t: &[Option<String>], i: &mut usize) -> Vdf {
        let mut m = Vec::new();
        while *i < t.len() {
            let Some(k) = t[*i].clone() else {
                *i += 1;
                continue;
            };
            *i += 1;
            if k == "\u{0}}" {
                break;
            }
            match t.get(*i) {
                Some(None) => {
                    *i += 1;
                    m.push((k, group(t, i)));
                }
                Some(Some(v)) if v != "\u{0}}" => {
                    m.push((k, Vdf::Str(v.clone())));
                    *i += 1;
                }
                _ => {}
            }
        }
        Vdf::Map(m)
    }
    let mut i = 0;
    group(&tokens, &mut i)
}

// ---------- Steam ----------

/// Cartelle delle librerie di Steam (ognuna ha dentro "steamapps").
pub fn steam_libraries(steam: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam.to_path_buf()];
    if let Ok(t) = fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
        let v = parse_vdf(&t);
        if let Some(root) = v.get("libraryfolders") {
            for (_, lib) in root.entries() {
                // formato nuovo: { "path" "D:\\SteamLibrary" ... }, vecchio: "1" "D:\\SteamLibrary"
                let p = lib.get("path").and_then(|p| p.str()).or(lib.str());
                if let Some(p) = p {
                    let p = PathBuf::from(p);
                    if !libs.iter().any(|l| same_path(l, &p)) {
                        libs.push(p);
                    }
                }
            }
        }
    }
    libs
}

fn same_path(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    n(a) == n(b)
}

/// Ultime partite per appid lette da userdata/*/config/localconfig.vdf (prende la più recente tra gli account).
pub fn steam_last_played(steam: &Path) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let Ok(users) = fs::read_dir(steam.join("userdata")) else { return out };
    for u in users.flatten() {
        let Ok(t) = fs::read_to_string(u.path().join("config").join("localconfig.vdf")) else { continue };
        let v = parse_vdf(&t);
        let apps = v.path(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"]).or_else(|| v.path(&["UserLocalConfigStore", "Software", "Valve", "Steam", "Apps"]));
        for (id, app) in apps.map(|a| a.entries()).unwrap_or(&[]) {
            if let Some(t) = app.get("LastPlayed").and_then(|x| x.str()).and_then(|x| x.parse::<u64>().ok()) {
                let e = out.entry(id.clone()).or_insert(0);
                *e = (*e).max(t);
            }
        }
    }
    out
}

/// Un gioco da un file appmanifest_<id>.acf.
pub fn steam_game(lib: &Path, acf: &str, played: &HashMap<String, u64>) -> Option<Game> {
    let v = parse_vdf(acf);
    let st = v.get("AppState")?;
    let s = |k: &str| st.get(k).and_then(|x| x.str()).unwrap_or("").to_string();
    let id = s("appid");
    let dir = s("installdir");
    if id.is_empty() || dir.is_empty() || id == "228980" {
        return None; // 228980 = Steamworks Common Redistributables, non è un gioco
    }
    let path = lib.join("steamapps").join("common").join(&dir);
    let size = s("SizeOnDisk").parse().unwrap_or(0);
    let acf_played: u64 = s("LastPlayed").parse().unwrap_or(0);
    let last_played = acf_played.max(played.get(&id).copied().unwrap_or(0));
    let shader = lib.join("steamapps").join("shadercache").join(&id);
    Some(Game {
        launcher: "steam",
        name: if s("name").is_empty() { dir.clone() } else { s("name") },
        drive: crate::programs::drive_of(&path.to_string_lossy()).unwrap_or_default(),
        path: path.to_string_lossy().into_owned(),
        size,
        last_played,
        played_source: if last_played > 0 { "steam" } else { "" },
        shader_bytes: if shader.is_dir() { crate::mover::total_size(&shader) } else { 0 },
        id,
    })
}

pub fn steam_games(steam: &Path) -> Vec<Game> {
    let played = steam_last_played(steam);
    let mut out = Vec::new();
    for lib in steam_libraries(steam) {
        let Ok(rd) = fs::read_dir(lib.join("steamapps")) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.starts_with("appmanifest_") && n.ends_with(".acf") {
                if let Ok(t) = fs::read_to_string(e.path()) {
                    if let Some(mut g) = steam_game(&lib, &t, &played) {
                        if g.size == 0 && Path::new(&g.path).is_dir() {
                            g.size = crate::mover::total_size(Path::new(&g.path));
                        }
                        out.push(g);
                    }
                }
            }
        }
    }
    out
}

// ---------- Epic ----------

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EpicItem {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    install_location: String,
    #[serde(default)]
    app_name: String,
    #[serde(default)]
    install_size: u64,
    #[serde(default)]
    b_is_application: Option<bool>,
}

/// Un gioco da un file .item dei manifest di Epic.
pub fn epic_game(json: &str) -> Option<Game> {
    let it: EpicItem = serde_json::from_str(json).ok()?;
    if it.install_location.is_empty() || it.b_is_application == Some(false) {
        return None;
    }
    Some(Game {
        launcher: "epic",
        id: it.app_name,
        name: it.display_name,
        drive: crate::programs::drive_of(&it.install_location).unwrap_or_default(),
        path: it.install_location,
        size: it.install_size,
        last_played: 0,
        played_source: "",
        shader_bytes: 0,
    })
}

pub fn epic_games(manifests: &Path) -> Vec<Game> {
    let Ok(rd) = fs::read_dir(manifests) else { return vec![] };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .filter_map(|t| epic_game(&t))
        .filter(|g| Path::new(&g.path).is_dir())
        .map(|mut g| {
            if g.size == 0 {
                g.size = crate::mover::total_size(Path::new(&g.path));
            }
            g
        })
        .collect()
}

/// Tutti i giochi di Steam ed Epic, dal più grande. Dove il launcher non registra
/// l'ultima partita usa l'ultimo avvio del gioco (Prefetch di Windows, se leggibile).
pub fn list(steam: Option<&Path>, epic_manifests: Option<&Path>, windir: Option<&Path>) -> Vec<Game> {
    let mut all = Vec::new();
    if let Some(s) = steam {
        all.extend(steam_games(s));
    }
    if let Some(m) = epic_manifests {
        all.extend(epic_games(m));
    }
    if let Some(w) = windir {
        let pf = crate::programs::prefetch_times(w);
        if !pf.is_empty() {
            for g in all.iter_mut().filter(|g| g.last_played == 0) {
                let t = crate::programs::last_used_in(Path::new(&g.path), &pf);
                if t > 0 {
                    g.last_played = t;
                    g.played_source = "avvio";
                }
            }
        }
    }
    all.sort_by(|a, b| b.size.cmp(&a.size));
    all
}

/// Cartella dei manifest di Epic (C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests).
pub fn epic_manifests() -> Option<PathBuf> {
    let pd = std::env::var_os("ProgramData")?;
    let p = PathBuf::from(pd).join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests");
    p.is_dir().then_some(p)
}

/// Indirizzo da aprire per gestire il gioco nel suo launcher.
pub fn launcher_url(launcher: &str, id: &str, action: &str) -> Option<String> {
    let id_ok = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    if !id_ok {
        return None;
    }
    match (launcher, action) {
        ("steam", "uninstall") => Some(format!("steam://uninstall/{id}")),
        ("steam", _) => Some(format!("steam://nav/games/details/{id}")),
        ("epic", _) => Some("com.epicgames.launcher://store/library".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACF: &str = r#"
"AppState"
{
	"appid"		"1085660"
	"Universe"		"1"
	"name"		"Destiny 2"
	"StateFlags"		"4"
	"installdir"		"Destiny 2"
	"LastUpdated"		"1700000000"
	"LastPlayed"		"1690000000"
	"SizeOnDisk"		"105000000000"
	"UserConfig"
	{
		"language"		"italian"
	}
}"#;

    #[test]
    fn parses_appmanifest() {
        let lib = Path::new("D:\\SteamLibrary");
        let g = steam_game(lib, ACF, &HashMap::new()).unwrap();
        assert_eq!(g.id, "1085660");
        assert_eq!(g.name, "Destiny 2");
        assert_eq!(g.size, 105_000_000_000);
        assert_eq!(g.last_played, 1_690_000_000);
        assert_eq!(g.played_source, "steam");
        assert!(g.path.ends_with("Destiny 2"));
        // la data di localconfig vince se è più recente
        let mut m = HashMap::new();
        m.insert("1085660".to_string(), 1_695_000_000);
        assert_eq!(steam_game(lib, ACF, &m).unwrap().last_played, 1_695_000_000);
    }

    #[test]
    fn libraries_and_localconfig() {
        let t = tempfile::tempdir().unwrap();
        let steam = t.path().join("Steam");
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        let other = t.path().join("Lib2");
        fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"apps\" {{ \"10\" \"123\" }}\n\t}}\n}}",
                steam.display().to_string().replace('\\', "\\\\"),
                other.display().to_string().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        let libs = steam_libraries(&steam);
        assert_eq!(libs.len(), 2);
        fs::create_dir_all(steam.join("userdata/123/config")).unwrap();
        fs::write(
            steam.join("userdata/123/config/localconfig.vdf"),
            "\"UserLocalConfigStore\" { \"Software\" { \"Valve\" { \"Steam\" { \"apps\" { \"570\" { \"LastPlayed\" \"1700000123\" } } } } } }",
        )
        .unwrap();
        assert_eq!(steam_last_played(&steam).get("570"), Some(&1_700_000_123));

        // un gioco nella seconda libreria, senza SizeOnDisk: misura la cartella
        fs::create_dir_all(other.join("steamapps/common/Gioco")).unwrap();
        fs::write(other.join("steamapps/common/Gioco/data.pak"), vec![0u8; 3000]).unwrap();
        fs::write(other.join("steamapps/appmanifest_570.acf"), "\"AppState\" { \"appid\" \"570\" \"name\" \"Gioco\" \"installdir\" \"Gioco\" }").unwrap();
        let g = steam_games(&steam);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].size, 3000);
        assert_eq!(g[0].last_played, 1_700_000_123);
    }

    #[test]
    fn parses_epic_item() {
        let j = r#"{"FormatVersion":0,"DisplayName":"Fortnite","InstallLocation":"C:\\Program Files\\Epic Games\\Fortnite","AppName":"Fortnite","InstallSize":38000000000,"bIsApplication":true}"#;
        let g = epic_game(j).unwrap();
        assert_eq!(g.name, "Fortnite");
        assert_eq!(g.size, 38_000_000_000);
        assert_eq!(g.launcher, "epic");
        assert!(epic_game(r#"{"DisplayName":"x","InstallLocation":""}"#).is_none());
    }

    #[test]
    fn urls_are_safe() {
        assert_eq!(launcher_url("steam", "570", "uninstall").unwrap(), "steam://uninstall/570");
        assert_eq!(launcher_url("steam", "570", "move").unwrap(), "steam://nav/games/details/570");
        assert!(launcher_url("steam", "570&x", "uninstall").is_none());
        assert!(launcher_url("steam", "", "uninstall").is_none());
    }
}
