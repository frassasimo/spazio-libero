//! "Mangia-spazio" noti di Windows: guasti e sprechi segnalati spesso sui forum.
//! Ogni controllo misura, dà un semaforo e spiega. Dove Microsoft offre un comando
//! ufficiale (DISM, pnputil, vssadmin) c'è un'azione, che parte solo dopo la
//! conferma dell'utente. Regola fissa: i file di Windows\Installer e del
//! DriverStore non si cancellano mai a mano.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::safety::Env;
use crate::suggest::human;

const GB: u64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Tutto a posto.
    Ok,
    /// Da sapere, nessuna urgenza.
    Info,
    /// Vale la pena intervenire.
    Warn,
    /// Spreco grosso o guasto noto.
    Bad,
}

#[derive(Debug, Clone, Serialize)]
pub struct HogAction {
    pub id: &'static str,
    pub label: &'static str,
    /// Domanda di conferma mostrata prima di eseguire.
    pub confirm: String,
    pub needs_admin: bool,
    /// true per i comandi che durano minuti (DISM).
    pub slow: bool,
    /// true se apre solo una pagina di Windows (nessuna modifica).
    pub opens_settings: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hog {
    pub id: &'static str,
    pub name: &'static str,
    pub bytes: Option<u64>,
    /// Spazio che l'azione può liberare, se si sa.
    pub freeable: Option<u64>,
    pub level: Level,
    pub text: String,
    pub action: Option<HogAction>,
}

fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_symlink() => 0,
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

fn settings(id: &'static str, label: &'static str) -> Option<HogAction> {
    Some(HogAction { id, label, confirm: String::new(), needs_admin: false, slow: false, opens_settings: true })
}

// ---------- regole pure (testabili) ----------

/// Un driver di terze parti nel DriverStore (da `pnputil /enum-drivers`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DriverEntry {
    /// Nome pubblicato, es. "oem12.inf".
    pub driver: String,
    /// Percorso del file .inf nel DriverStore.
    pub original_file_name: String,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub class_name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

fn version_key(v: &str) -> Vec<u64> {
    v.split(['.', ',']).map(|p| p.trim().parse().unwrap_or(0)).collect()
}

fn inf_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_lowercase()
}

/// Legge l'uscita di `pnputil /enum-drivers`. Le etichette cambiano con la lingua
/// di Windows, quindi riconosco i campi dal valore: oemNN.inf, nome .inf originale,
/// {GUID} della classe, «data versione». Il produttore segue il nome originale,
/// il tipo precede il GUID.
pub fn parse_pnputil(out: &str) -> Vec<DriverEntry> {
    let mut list = Vec::new();
    for block in out.replace("\r\n", "\n").split("\n\n") {
        let vals: Vec<&str> = block.lines().filter_map(|l| l.split_once(':').map(|(_, v)| v.trim())).collect();
        let Some(published) = vals.iter().find(|v| is_oem_inf(v)) else { continue };
        let Some(oi) = vals.iter().position(|v| v.to_ascii_lowercase().ends_with(".inf") && !is_oem_inf(v)) else { continue };
        let gi = vals.iter().position(|v| v.starts_with('{'));
        let version = vals.iter().find_map(|v| {
            let (date, ver) = v.rsplit_once(' ')?;
            (!date.trim().is_empty() && ver.split('.').count() >= 3 && ver.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())))
                .then(|| ver.to_string())
        });
        list.push(DriverEntry {
            driver: published.to_string(),
            original_file_name: vals[oi].to_string(),
            provider_name: vals.get(oi + 1).filter(|v| !v.starts_with('{')).map(|v| v.to_string()),
            class_name: gi.and_then(|g| g.checked_sub(1)).filter(|&c| c > oi + 1).map(|c| vals[c].to_string()),
            version,
        });
    }
    list
}

/// Versioni vecchie dello stesso driver: stesso file .inf, produttore e tipo,
/// tutte tranne la più recente. Restituisce gli indici.
pub fn old_drivers(list: &[DriverEntry]) -> Vec<usize> {
    use std::collections::HashMap;
    let mut groups: HashMap<(String, String, String), Vec<usize>> = HashMap::new();
    for (i, d) in list.iter().enumerate() {
        let key = (
            inf_name(&d.original_file_name),
            d.provider_name.clone().unwrap_or_default().to_lowercase(),
            d.class_name.clone().unwrap_or_default().to_lowercase(),
        );
        groups.entry(key).or_default().push(i);
    }
    let mut out = Vec::new();
    for (_, mut g) in groups {
        if g.len() < 2 {
            continue;
        }
        g.sort_by_key(|&i| std::cmp::Reverse(version_key(list[i].version.as_deref().unwrap_or(""))));
        out.extend(g.into_iter().skip(1));
    }
    out.sort();
    out
}

/// Nome di un driver pubblicato valido per pnputil (oemNN.inf): niente altro passa.
pub fn is_oem_inf(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.strip_prefix("oem")
        .and_then(|r| r.strip_suffix(".inf"))
        .map(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(false)
}

/// Cartelle dei vecchi installer NVIDIA (nomi lunghi esadecimali).
/// "config", "latest" e i file come status.json restano.
pub fn is_nvidia_package_dir(name: &str) -> bool {
    name.len() >= 16 && name.chars().all(|c| c.is_ascii_hexdigit())
}

/// Valore "senza limite" delle copie shadow (Win32_ShadowStorage.MaxSpace).
pub fn is_unbounded(max_space: u64, volume_size: u64) -> bool {
    max_space == u64::MAX || (volume_size > 0 && max_space >= volume_size)
}

fn level_for(bytes: u64, warn: u64, bad: u64) -> Level {
    if bytes >= bad {
        Level::Bad
    } else if bytes >= warn {
        Level::Warn
    } else {
        Level::Ok
    }
}

// ---------- controlli ----------

fn installer(env: &Env) -> Option<Hog> {
    let dir = env.windir.as_ref()?.join("Installer");
    let bytes = dir_size(&dir);
    let level = level_for(bytes, 15 * GB, 40 * GB);
    let text = if level == Level::Ok {
        "Copie che servono a riparare e disinstallare i programmi. Dimensione normale.".to_string()
    } else {
        format!(
            "Copie che servono a riparare e disinstallare i programmi: {}. Non si cancellano a mano, rischi di non poter più aggiornare o togliere i programmi. Per ridurla disinstalla i programmi grandi che non usi (es. vecchie versioni di Office, SDK, giochi).",
            human(bytes)
        )
    };
    Some(Hog { id: "installer", name: "Windows\\Installer", bytes: Some(bytes), freeable: None, level, text, action: settings("open_programs", "Vedi i programmi") })
}

fn cbs_logs(env: &Env) -> Option<Hog> {
    let dir = env.windir.as_ref()?.join("Logs").join("CBS");
    let old = cbs_old_files(&dir);
    let freeable: u64 = old.iter().map(|(_, s)| s).sum();
    let bytes = dir_size(&dir);
    let level = level_for(freeable, GB, 5 * GB);
    let text = if level == Level::Ok {
        "Registri di Windows Update. Dimensione normale.".to_string()
    } else {
        format!(
            "Registri vecchi di Windows Update cresciuti troppo: {} si possono togliere. Il registro in uso resta. Vanno nel Cestino.",
            human(freeable)
        )
    };
    let action = (freeable > 0).then(|| HogAction {
        id: "clean_cbs",
        label: "Pulisci",
        confirm: format!("Spostare nel Cestino {} di registri vecchi di Windows Update?", human(freeable)),
        needs_admin: true,
        slow: false,
        opens_settings: false,
    });
    Some(Hog { id: "cbs", name: "Registri CBS", bytes: Some(bytes), freeable: Some(freeable), level, text, action })
}

/// Registri CBS archiviati (CbsPersist_*.log / .cab): il CBS.log in uso non c'è.
fn cbs_old_files(dir: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(rd) = fs::read_dir(dir) else { return vec![] };
    rd.flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            let ok = n.starts_with("cbspersist_") && (n.ends_with(".log") || n.ends_with(".cab"));
            let md = e.metadata().ok()?;
            (ok && md.is_file()).then(|| (e.path(), md.len()))
        })
        .collect()
}

fn capability_wal(env: &Env) -> Option<Hog> {
    let f = env.program_data.as_ref()?.join("Microsoft\\Windows\\CapabilityAccessManager\\CapabilityAccessManager.db-wal");
    let bytes = fs::metadata(&f).ok()?.len();
    let level = level_for(bytes, GB, 5 * GB);
    let text = if level == Level::Ok {
        "File di Windows per i permessi delle app. Dimensione normale.".to_string()
    } else {
        format!(
            "È un guasto noto di Windows: questo file dovrebbe restare piccolo e invece è arrivato a {}. Microsoft lo ha corretto con un aggiornamento: installa gli ultimi aggiornamenti e riavvia. Non cancellarlo a mano.",
            human(bytes)
        )
    };
    Some(Hog { id: "capability_wal", name: "CapabilityAccessManager.db-wal", bytes: Some(bytes), freeable: None, level, text, action: (level != Level::Ok).then(|| settings("open_windows_update", "Apri Windows Update")).flatten() })
}

fn search_index(env: &Env) -> Option<Hog> {
    let base = env.program_data.as_ref()?.join("Microsoft\\Search\\Data\\Applications\\Windows");
    let bytes = ["Windows.db", "Windows.edb"].iter().filter_map(|n| fs::metadata(base.join(n)).ok()).map(|m| m.len()).sum::<u64>()
        + fs::metadata(base.join("Windows-gather.db")).map(|m| m.len()).unwrap_or(0);
    if bytes == 0 {
        return None;
    }
    let level = level_for(bytes, 4 * GB, 20 * GB);
    let text = if level == Level::Ok {
        "L'indice che rende veloce la ricerca di Windows. Dimensione normale.".to_string()
    } else {
        format!(
            "L'indice della ricerca di Windows occupa {}. Di solito basta 1 GB: escludi le cartelle che non cerchi mai e premi «Ricrea» nelle Opzioni di indicizzazione.",
            human(bytes)
        )
    };
    Some(Hog { id: "search_index", name: "Indice di ricerca", bytes: Some(bytes), freeable: None, level, text, action: settings("open_indexing", "Opzioni di indicizzazione") })
}

fn nvidia(env: &Env) -> Option<Hog> {
    let dir = env.program_data.as_ref()?.join("NVIDIA Corporation\\Downloader");
    let rd = fs::read_dir(&dir).ok()?;
    let freeable: u64 = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false) && is_nvidia_package_dir(&e.file_name().to_string_lossy()))
        .map(|e| dir_size(&e.path()))
        .sum();
    let level = level_for(freeable, GB, 3 * GB);
    let text = if freeable == 0 {
        "Nessun vecchio installer dei driver NVIDIA.".to_string()
    } else {
        format!("Installer dei driver NVIDIA già usati: {}. Il driver installato non ne ha bisogno. Vanno nel Cestino.", human(freeable))
    };
    let action = (freeable > 0).then(|| HogAction {
        id: "clean_nvidia",
        label: "Pulisci",
        confirm: format!("Spostare nel Cestino {} di vecchi installer NVIDIA?", human(freeable)),
        needs_admin: true,
        slow: false,
        opens_settings: false,
    });
    Some(Hog { id: "nvidia", name: "Installer NVIDIA", bytes: Some(freeable), freeable: Some(freeable), level, text, action })
}

fn recall(env: &Env) -> Option<Hog> {
    let dir = env.local_appdata.as_ref()?.join("CoreAIPlatform.00\\UKP");
    if !dir.is_dir() {
        return None;
    }
    let bytes = dir_size(&dir);
    let level = level_for(bytes, 10 * GB, 50 * GB);
    Some(Hog {
        id: "recall",
        name: "Istantanee di Recall",
        bytes: (bytes > 0).then_some(bytes),
        freeable: None,
        level: if bytes == 0 { Level::Info } else { level },
        text: "Recall salva istantanee dello schermo per ritrovare quello che hai visto. Puoi abbassare lo spazio massimo o cancellarle da Impostazioni › Privacy e sicurezza › Recall e istantanee.".into(),
        action: settings("open_privacy", "Apri le impostazioni"),
    })
}

fn windows_old(env: &Env) -> Option<Hog> {
    let w = env.windir.as_ref()?;
    let old = w.parent()?.join("Windows.old");
    let md = fs::metadata(&old).ok()?;
    let days = md.modified().ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs() / 86_400).unwrap_or(0);
    let level = if days >= 10 { Level::Warn } else { Level::Info };
    let text = if days >= 10 {
        format!("Copia della versione precedente di Windows, di {days} giorni fa. Se tutto funziona, eliminala da Impostazioni › Sistema › Archiviazione › File temporanei («Installazioni precedenti di Windows»).")
    } else {
        "Copia della versione precedente di Windows: serve per tornare indietro nei primi 10 giorni. Aspetta prima di eliminarla.".into()
    };
    Some(Hog { id: "windows_old", name: "Windows.old", bytes: None, freeable: None, level, text, action: settings("open_storage", "Apri Archiviazione") })
}

fn winsxs(env: &Env) -> Option<Hog> {
    env.windir.as_ref()?;
    Some(Hog {
        id: "winsxs",
        name: "Componenti di Windows (WinSxS)",
        bytes: None,
        freeable: None,
        level: Level::Info,
        text: "Windows tiene le versioni vecchie dei suoi componenti dopo gli aggiornamenti. Il comando ufficiale DISM toglie quelle che non servono più (di solito 1-5 GB). Dura 5-15 minuti; dopo non potrai disinstallare gli aggiornamenti già installati.".into(),
        action: Some(HogAction {
            id: "dism_cleanup",
            label: "Pulisci con DISM",
            confirm: "Avviare la pulizia ufficiale dei componenti di Windows (DISM)? Dura qualche minuto e dopo non potrai disinstallare gli aggiornamenti già installati.".into(),
            needs_admin: true,
            slow: true,
            opens_settings: false,
        }),
    })
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::system::{is_admin, run_hidden};

    pub fn drivers() -> Option<Hog> {
        if !is_admin() {
            return Some(Hog {
                id: "drivers",
                name: "Driver vecchi",
                bytes: None,
                freeable: None,
                level: Level::Info,
                text: "Windows tiene le versioni vecchie dei driver. Per controllarle apri SpazioLibero come amministratore.".into(),
                action: None,
            });
        }
        let (list, old) = driver_list().ok()?;
        let freeable: u64 = old.iter().map(|&i| driver_size(&list[i])).sum();
        let level = if old.is_empty() { Level::Ok } else { level_for(freeable, 500_000_000, 3 * GB).max_info() };
        let text = if old.is_empty() {
            "Nessuna versione vecchia dei driver: tutto a posto.".to_string()
        } else {
            format!(
                "{} versioni vecchie di driver ({}). Le tolgo con il comando ufficiale pnputil, senza forzare: se un driver è ancora in uso, Windows lo lascia.",
                old.len(),
                human(freeable)
            )
        };
        let action = (!old.is_empty()).then(|| HogAction {
            id: "delete_old_drivers",
            label: "Togli i vecchi",
            confirm: format!("Togliere {} versioni vecchie di driver con pnputil? I driver in uso restano.", old.len()),
            needs_admin: true,
            slow: false,
            opens_settings: false,
        });
        Some(Hog { id: "drivers", name: "Driver vecchi", bytes: Some(freeable), freeable: Some(freeable), level, text, action })
    }

    trait MaxInfo {
        fn max_info(self) -> Level;
    }
    impl MaxInfo for Level {
        fn max_info(self) -> Level {
            if self == Level::Ok { Level::Info } else { self }
        }
    }

    pub fn driver_list() -> Result<(Vec<DriverEntry>, Vec<usize>), String> {
        let out = run_hidden("pnputil", &["/enum-drivers"])?;
        let mut list = parse_pnputil(&out);
        // Cartella del pacchetto nel DriverStore (per misurarlo), dal registro di Windows.
        let db = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey("SYSTEM\\DriverDatabase\\DriverInfFiles").ok();
        let windir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        for d in &mut list {
            let pkg: Option<String> = db.as_ref().and_then(|k| k.open_subkey(&d.driver).ok()).and_then(|k| k.get_value("Active").ok());
            if let Some(p) = pkg {
                d.original_file_name = format!("{windir}\\System32\\DriverStore\\FileRepository\\{p}\\{}", d.original_file_name);
            }
        }
        let old = old_drivers(&list);
        Ok((list, old))
    }

    fn driver_size(d: &DriverEntry) -> u64 {
        let p = Path::new(&d.original_file_name);
        if !p.is_absolute() {
            return 0; // cartella non trovata nel registro: meglio «?» che misurare la cartella sbagliata
        }
        p.parent().map(dir_size).unwrap_or(0)
    }

    pub fn shadow() -> Option<Hog> {
        if !is_admin() {
            return None;
        }
        let rows = crate::wmiq::shadow_storage()?;
        if rows.is_empty() {
            return None;
        }
        let used: u64 = rows.iter().map(|r| r.1).sum();
        let max = rows.iter().map(|r| r.0).max().unwrap_or(0);
        let total = crate::drives::list().iter().find(|d| d.path.eq_ignore_ascii_case("C:\\")).map(|d| d.total).unwrap_or(0);
        let unbounded = is_unbounded(max, total);
        Some(Hog {
            id: "shadow",
            name: "Copie shadow (punti di ripristino)",
            bytes: Some(used),
            freeable: None,
            level: if unbounded { Level::Warn } else { Level::Ok },
            text: if unbounded {
                format!("Lo spazio per i punti di ripristino non ha limite (ora ne usano {}). In Spazio nascosto, «Apri Protezione sistema» ti porta al pannello di Windows dove metti un limite (consiglio il 5%): i punti più vecchi si cancellano da soli.", human(used))
            } else {
                format!("Lo spazio per i punti di ripristino ha un limite. Ora ne usano {}.", human(used))
            },
            // Il pulsante per il pannello di Windows è nella sezione Spazio nascosto.
            action: None,
        })
    }

    pub fn run(id: &str, env: &Env) -> Result<Done, String> {
        let admin = || if is_admin() { Ok(()) } else { Err("Serve l'amministratore".to_string()) };
        let open = |target: &str| -> Result<Done, String> {
            let _ = run_hidden("explorer.exe", &[target]); // explorer risponde sempre con un errore finto
            Ok(Done::msg("Aperto"))
        };
        match id {
            "open_windows_update" => open("ms-settings:windowsupdate"),
            "open_privacy" => open("ms-settings:privacy"),
            "open_storage" => open("ms-settings:storagesense"),
            "open_indexing" => run_hidden("control.exe", &["srchadmin.dll"]).map(|_| Done::msg("Aperto")),
            "clean_cbs" => {
                admin()?;
                let dir = env.windir.as_ref().ok_or("Cartella di Windows non trovata")?.join("Logs\\CBS");
                trash_all(cbs_old_files(&dir))
            }
            "clean_nvidia" => {
                admin()?;
                let dir = env.program_data.as_ref().ok_or("ProgramData non trovata")?.join("NVIDIA Corporation\\Downloader");
                let items = fs::read_dir(&dir)
                    .map_err(|e| e.to_string())?
                    .flatten()
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false) && is_nvidia_package_dir(&e.file_name().to_string_lossy()))
                    .map(|e| (e.path(), dir_size(&e.path())))
                    .collect();
                trash_all(items)
            }
            "delete_old_drivers" => {
                admin()?;
                let (list, old) = driver_list()?;
                let (mut ok, mut kept, mut freed) = (0, 0, 0u64);
                for i in old {
                    let d = &list[i];
                    if !is_oem_inf(&d.driver) {
                        continue;
                    }
                    let size = driver_size(d);
                    match run_hidden("pnputil", &["/delete-driver", &d.driver]) {
                        Ok(_) => {
                            ok += 1;
                            freed += size;
                        }
                        Err(_) => kept += 1,
                    }
                }
                Ok(Done::msg(format!(
                    "Tolte {ok} versioni vecchie, liberati {}.{}",
                    human(freed),
                    if kept > 0 { format!(" {kept} lasciate perché ancora in uso.") } else { String::new() }
                )))
            }
            "dism_cleanup" => {
                admin()?;
                run_hidden("dism.exe", &["/Online", "/Cleanup-Image", "/StartComponentCleanup", "/Quiet", "/NoRestart"])
                    .map(|_| Done::msg("Pulizia dei componenti di Windows completata."))
            }
            _ => Err("Azione sconosciuta".into()),
        }
    }

    fn trash_all(items: Vec<(PathBuf, u64)>) -> Result<Done, String> {
        let mut freed = 0;
        let mut bad = 0;
        let mut trashed = Vec::new();
        for (p, s) in items {
            match trash::delete(&p) {
                Ok(()) => {
                    freed += s;
                    trashed.push((p, s));
                }
                Err(_) => bad += 1,
            }
        }
        Ok(Done {
            message: format!(
                "Spostati nel Cestino {}: per 7 giorni puoi rimetterli a posto.{}",
                human(freed),
                if bad > 0 { format!(" {bad} elementi non spostati perché in uso.") } else { String::new() }
            ),
            trashed,
        })
    }
}

/// Tutti i controlli. Alcuni richiedono l'amministratore e senza vengono saltati.
pub fn measure(env: &Env) -> Vec<Hog> {
    use rayon::prelude::*;
    #[allow(unused_mut)]
    let mut checks: Vec<fn(&Env) -> Option<Hog>> =
        vec![installer, cbs_logs, capability_wal, search_index, nvidia, recall, windows_old, winsxs];
    #[cfg(windows)]
    checks.extend([(|_| win::drivers()) as fn(&Env) -> Option<Hog>, |_| win::shadow()]);
    let mut out: Vec<Hog> = checks.par_iter().filter_map(|c| c(env)).collect();
    // prima i problemi più grossi
    out.sort_by_key(|h| (std::cmp::Reverse(h.level as u8), std::cmp::Reverse(h.freeable.or(h.bytes).unwrap_or(0))));
    out
}

/// Esito di un'azione: il messaggio per l'utente e cosa è finito nel Cestino.
#[derive(Debug, Default)]
pub struct Done {
    pub message: String,
    pub trashed: Vec<(PathBuf, u64)>,
}

impl Done {
    pub fn msg(m: impl Into<String>) -> Self {
        Done { message: m.into(), trashed: vec![] }
    }
}

/// Esegue l'azione scelta dall'utente (dopo la conferma nell'interfaccia).
pub fn run(id: &str, env: &Env) -> Result<Done, String> {
    #[cfg(windows)]
    {
        win::run(id, env)
    }
    #[cfg(not(windows))]
    {
        let _ = (id, env);
        Err("Solo su Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(drv: &str, inf: &str, ver: &str) -> DriverEntry {
        DriverEntry {
            driver: drv.into(),
            original_file_name: format!("C:\\Windows\\System32\\DriverStore\\FileRepository\\{inf}_amd64_x\\{inf}"),
            provider_name: Some("NVIDIA".into()),
            class_name: Some("Display".into()),
            version: Some(ver.into()),
        }
    }

    #[test]
    fn keeps_newest_driver() {
        let list = vec![
            d("oem3.inf", "nv_dispi.inf", "31.0.15.3623"),
            d("oem9.inf", "nv_dispi.inf", "32.0.15.6094"),
            d("oem4.inf", "nv_dispi.inf", "31.0.15.5222"),
            d("oem5.inf", "altro.inf", "1.0"),
        ];
        assert_eq!(old_drivers(&list), vec![0, 2]);
    }

    #[test]
    fn pnputil_italiano() {
        let out = "Utilità PnP Microsoft\r\n\r\nNome pubblicato:     oem3.inf\r\nNome originale:      nvlddmkm.inf\r\nNome provider:       NVIDIA\r\nNome classe:         Schede video\r\nGUID classe:         {4d36e968-e325-11ce-bfc1-08002be10318}\r\nVersione driver:     23/05/2023 31.0.15.3623\r\nNome firmatario:     Microsoft Windows Hardware Compatibility Publisher\r\n\r\nNome pubblicato:     oem7.inf\r\nNome originale:      nvlddmkm.inf\r\nNome provider:       NVIDIA\r\nNome classe:         Schede video\r\nGUID classe:         {4d36e968-e325-11ce-bfc1-08002be10318}\r\nVersione driver:     10/01/2024 31.0.15.5222\r\nNome firmatario:     Microsoft Windows Hardware Compatibility Publisher\r\n";
        let l = parse_pnputil(out);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].driver, "oem3.inf");
        assert_eq!(l[0].original_file_name, "nvlddmkm.inf");
        assert_eq!(l[0].provider_name.as_deref(), Some("NVIDIA"));
        assert_eq!(l[0].class_name.as_deref(), Some("Schede video"));
        assert_eq!(l[1].version.as_deref(), Some("31.0.15.5222"));
        assert_eq!(old_drivers(&l), vec![0]);
    }

    #[test]
    fn only_oem_inf_names() {
        assert!(is_oem_inf("oem12.inf"));
        assert!(is_oem_inf("OEM3.INF"));
        assert!(!is_oem_inf("oem.inf"));
        assert!(!is_oem_inf("oem1.inf & del"));
        assert!(!is_oem_inf("nv_dispi.inf"));
    }

    #[test]
    fn nvidia_dirs() {
        assert!(is_nvidia_package_dir("5d4b9a7f3c2e1a0b9c8d7e6f5a4b3c2d"));
        assert!(!is_nvidia_package_dir("config"));
        assert!(!is_nvidia_package_dir("latest"));
        assert!(!is_nvidia_package_dir("status.json"));
    }

    #[test]
    fn unbounded_shadow() {
        assert!(is_unbounded(u64::MAX, 500 * GB));
        assert!(is_unbounded(600 * GB, 500 * GB));
        assert!(!is_unbounded(50 * GB, 500 * GB));
    }

    #[test]
    fn cbs_only_archived_logs() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("CBS.log"), "in uso").unwrap();
        fs::write(t.path().join("CbsPersist_20260101.cab"), vec![0u8; 100]).unwrap();
        fs::write(t.path().join("CbsPersist_20260102.log"), vec![0u8; 50]).unwrap();
        let mut old: Vec<_> = cbs_old_files(t.path()).into_iter().map(|(p, s)| (p.file_name().unwrap().to_string_lossy().into_owned(), s)).collect();
        old.sort();
        assert_eq!(old, vec![("CbsPersist_20260101.cab".into(), 100), ("CbsPersist_20260102.log".into(), 50)]);
    }

    #[test]
    fn measures_fake_windows() {
        let t = tempfile::tempdir().unwrap();
        let w = t.path().join("Windows");
        fs::create_dir_all(w.join("Installer")).unwrap();
        fs::create_dir_all(w.join("Logs/CBS")).unwrap();
        let env = Env { windir: Some(w), ..Default::default() };
        let hogs = measure(&env);
        assert!(hogs.iter().any(|h| h.id == "installer" && h.level == Level::Ok));
        assert!(hogs.iter().any(|h| h.id == "winsxs"));
    }
}
