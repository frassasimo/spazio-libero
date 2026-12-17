//! Salute dei dischi: i dati che Windows legge già (Get-PhysicalDisk e
//! Get-StorageReliabilityCounter). Quando un dato manca si dice "non disponibile",
//! mai un falso "tutto bene".

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct Raw {
    pub number: i64,
    pub name: Option<String>,
    pub media: Option<String>,
    pub bus: Option<String>,
    pub health: Option<String>,
    pub size: Option<u64>,
    pub wear: Option<u64>,
    pub temp: Option<u64>,
    pub temp_max: Option<u64>,
    pub hours: Option<u64>,
    pub read_err: Option<u64>,
    pub write_err: Option<u64>,
    #[serde(deserialize_with = "letters")]
    pub letters: Vec<String>,
}

/// PowerShell scrive un array di un solo elemento come testo semplice: accetta entrambi.
fn letters<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum L {
        One(String),
        Many(Vec<String>),
        None(()),
    }
    Ok(match L::deserialize(d)? {
        L::One(s) => vec![s],
        L::Many(v) => v,
        L::None(()) => vec![],
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DiskHealth {
    pub number: i64,
    pub name: String,
    /// "ssd", "hdd" o "".
    pub media: String,
    pub bus: String,
    pub size: u64,
    /// Lettere dei dischi su questo disco fisico, es. ["C:\\", "D:\\"].
    pub drives: Vec<String>,
    /// Usura dell'SSD in percentuale (0 = nuovo).
    pub wear: Option<u64>,
    pub temp: Option<u64>,
    pub hours: Option<u64>,
    /// Errori di lettura o scrittura che il disco non è riuscito a correggere.
    pub errors: Option<u64>,
    /// "ok", "warn", "bad" oppure "unknown" (Windows non dà dati).
    pub verdict: &'static str,
    /// true se abbiamo solo lo stato generale di Windows, senza i contatori.
    pub basic: bool,
    pub notes: Vec<String>,
}

fn media_of(m: &str) -> String {
    match m.to_ascii_lowercase().as_str() {
        "ssd" | "4" => "ssd".into(),
        "hdd" | "3" => "hdd".into(),
        _ => String::new(),
    }
}

/// Trasforma i dati di Windows in un giudizio con note in italiano.
pub fn judge(r: &Raw) -> DiskHealth {
    let media = media_of(r.media.as_deref().unwrap_or(""));
    let health = r.health.as_deref().unwrap_or("").to_ascii_lowercase();
    let errors = match (r.read_err, r.write_err) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
    };
    // Alcuni dischi danno 0 per "non so": la temperatura 0 non è reale.
    let temp = r.temp.filter(|t| *t > 0 && *t < 120);
    let basic = r.wear.is_none() && temp.is_none() && r.hours.is_none() && errors.is_none();
    let mut notes = Vec::new();
    let mut level = 0u8; // 0 ok, 1 warn, 2 bad
    match health.as_str() {
        "unhealthy" => {
            level = 2;
            notes.push("Windows lo segnala guasto: copia subito altrove i file importanti.".to_string());
        }
        "warning" => {
            level = level.max(1);
            notes.push("Windows segnala un problema su questo disco.".to_string());
        }
        _ => {}
    }
    if let Some(w) = r.wear {
        if w >= 90 {
            level = 2;
            notes.push(format!("Usura {w}%: l'SSD è vicino alla fine della vita. Fai una copia dei file importanti."));
        } else if w >= 70 {
            level = level.max(1);
            notes.push(format!("Usura {w}%: l'SSD è a buon punto della sua vita, tieni una copia dei file importanti."));
        }
    }
    if let Some(e) = errors.filter(|e| *e > 0) {
        level = level.max(1);
        notes.push(format!("{e} errori di lettura o scrittura non corretti: meglio non spostarci sopra file importanti."));
    }
    if let Some(t) = temp {
        let hot = if media == "hdd" { 55 } else { 70 };
        if t >= hot {
            level = level.max(1);
            notes.push(format!("Temperatura alta ({t} °C): controlla che il PC prenda aria."));
        }
    }
    let unknown = health.is_empty() || health == "unknown";
    let verdict = match level {
        2 => "bad",
        1 => "warn",
        _ if unknown && basic => "unknown",
        _ => "ok",
    };
    if basic && verdict != "bad" {
        notes.push(if unknown {
            "Questo disco non passa i dati di salute (succede con molti box USB).".to_string()
        } else {
            "Ho solo lo stato generale di Windows: per usura, temperatura ed errori apri SpazioLibero come amministratore.".to_string()
        });
    }
    let mut drives: Vec<String> = r.letters.iter().filter(|l| !l.trim().is_empty()).map(|l| format!("{}:\\", l.trim().trim_end_matches([':', '\\']))).collect();
    drives.sort();
    DiskHealth {
        number: r.number,
        name: r.name.clone().unwrap_or_default().trim().to_string(),
        media,
        bus: r.bus.clone().unwrap_or_default(),
        size: r.size.unwrap_or(0),
        drives,
        wear: r.wear,
        temp,
        hours: r.hours,
        errors,
        verdict,
        basic,
        notes,
    }
}

/// Legge l'output JSON dello script (un oggetto o un array).
pub fn parse(json: &str) -> Vec<DiskHealth> {
    let json = json.trim();
    let raws: Vec<Raw> = if json.starts_with('[') {
        serde_json::from_str(json).unwrap_or_default()
    } else {
        serde_json::from_str::<Raw>(json).map(|r| vec![r]).unwrap_or_default()
    };
    raws.iter().map(judge).collect()
}

/// Script PowerShell: dischi fisici, contatori di affidabilità (servono i permessi
/// di amministratore) e lettere dei dischi su ognuno.
pub const SCRIPT: &str = r#"$r=@(); foreach($d in Get-PhysicalDisk){ $c=$null; try { $c = $d | Get-StorageReliabilityCounter -ErrorAction Stop } catch {}
$l=@(Get-Partition -DiskNumber $d.DeviceId -ErrorAction SilentlyContinue | Where-Object { $_.DriveLetter } | ForEach-Object { [string]$_.DriveLetter })
$r += [pscustomobject]@{ Number=[int]$d.DeviceId; Name=$d.FriendlyName; Media=[string]$d.MediaType; Bus=[string]$d.BusType; Health=[string]$d.HealthStatus; Size=[uint64]$d.Size;
Wear=$c.Wear; Temp=$c.Temperature; TempMax=$c.TemperatureMax; Hours=$c.PowerOnHours; ReadErr=$c.ReadErrorsUncorrected; WriteErr=$c.WriteErrorsUncorrected; Letters=$l } }
ConvertTo-Json -InputObject $r -Depth 3 -Compress"#;

#[cfg(windows)]
pub fn check() -> Vec<DiskHealth> {
    crate::system::powershell(SCRIPT).map(|s| parse(&s)).unwrap_or_default()
}

#[cfg(not(windows))]
pub fn check() -> Vec<DiskHealth> {
    vec![]
}

/// Il giudizio peggiore tra i dischi fisici che contengono `drive` (es. "D:\\").
pub fn for_drive<'a>(all: &'a [DiskHealth], drive: &str) -> Option<&'a DiskHealth> {
    let rank = |v: &str| match v {
        "bad" => 3,
        "warn" => 2,
        "ok" => 1,
        _ => 0,
    };
    all.iter().filter(|d| d.drives.iter().any(|l| l.eq_ignore_ascii_case(drive))).max_by_key(|d| rank(d.verdict))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healthy_ssd_with_counters() {
        let j = r#"[{"Number":0,"Name":"Samsung SSD 980 ","Media":"SSD","Bus":"NVMe","Health":"Healthy","Size":1000204886016,"Wear":3,"Temp":41,"TempMax":70,"Hours":5120,"ReadErr":0,"WriteErr":0,"Letters":["C","D"]}]"#;
        let d = &parse(j)[0];
        assert_eq!(d.verdict, "ok");
        assert!(!d.basic);
        assert_eq!(d.name, "Samsung SSD 980");
        assert_eq!(d.drives, vec!["C:\\", "D:\\"]);
        assert_eq!(d.errors, Some(0));
        assert!(d.notes.is_empty());
    }

    #[test]
    fn single_object_and_single_letter() {
        // PowerShell con un solo disco e una sola lettera
        let j = r#"{"Number":1,"Name":"WDC","Media":"HDD","Bus":"SATA","Health":"Healthy","Size":2000,"Wear":null,"Temp":58,"Hours":30000,"ReadErr":12,"WriteErr":null,"Letters":"E"}"#;
        let d = &parse(j)[0];
        assert_eq!(d.drives, vec!["E:\\"]);
        assert_eq!(d.verdict, "warn");
        assert_eq!(d.errors, Some(12));
        assert_eq!(d.notes.len(), 2); // errori e temperatura alta per un disco meccanico
    }

    #[test]
    fn never_says_fine_without_data() {
        // senza amministratore: solo lo stato generale
        let j = r#"[{"Number":0,"Media":"SSD","Health":"Healthy","Letters":["C"]},{"Number":2,"Media":"Unspecified","Bus":"USB","Health":"Unknown","Letters":null}]"#;
        let all = parse(j);
        assert_eq!(all[0].verdict, "ok");
        assert!(all[0].basic);
        assert!(all[0].notes[0].contains("amministratore"));
        assert_eq!(all[1].verdict, "unknown");
        assert!(all[1].notes[0].contains("USB"));
        assert!(all[1].drives.is_empty());
    }

    #[test]
    fn worn_or_failing() {
        let j = r#"[{"Number":0,"Media":"SSD","Health":"Healthy","Wear":93,"Temp":0,"Letters":["C"]},{"Number":1,"Media":"HDD","Health":"Unhealthy","Letters":["D"]}]"#;
        let all = parse(j);
        assert_eq!(all[0].verdict, "bad");
        assert_eq!(all[0].temp, None); // 0 °C non è una temperatura vera
        assert_eq!(all[1].verdict, "bad");
        assert_eq!(for_drive(&all, "d:\\").unwrap().number, 1);
        assert!(for_drive(&all, "Z:\\").is_none());
    }
}
