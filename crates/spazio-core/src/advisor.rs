//! L'esperto offline del mini assistente: spiega in parole semplici cos'è un file
//! o una cartella e se si può eliminare. Funziona con regole note, senza internet.

use serde::Serialize;
use std::path::Path;

use crate::category::extension;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Si può eliminare senza problemi.
    Safe,
    /// Si può, ma guarda prima.
    Caution,
    /// Da non toccare.
    Keep,
    /// Non lo so.
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Advice {
    pub verdict: Verdict,
    pub text: String,
}

fn a(verdict: Verdict, text: &str) -> Advice {
    Advice { verdict, text: text.to_string() }
}

/// Cartelle con nome noto (confronto senza maiuscole).
const FOLDERS: &[(&str, Verdict, &str)] = &[
    ("windows", Verdict::Keep, "È Windows stesso: non toccarla mai."),
    ("program files", Verdict::Keep, "Qui ci sono i programmi installati. Per liberare spazio usa «Programmi installati» e disinstalla quelli che non usi."),
    ("program files (x86)", Verdict::Keep, "Programmi installati a 32 bit. Disinstallali da «Programmi installati», non cancellarli a mano."),
    ("programdata", Verdict::Keep, "Dati condivisi dei programmi: cancellarli può rompere i programmi."),
    ("appdata", Verdict::Caution, "Impostazioni e dati delle tue app. Le parti inutili (cache) le pulisco io in «Pulisci file inutili»."),
    ("$recycle.bin", Verdict::Keep, "È il Cestino: lo gestisci dalla voce «Cestino»."),
    ("system volume information", Verdict::Keep, "Punti di ripristino di Windows: si gestiscono da «Pulisci file inutili»."),
    ("temp", Verdict::Safe, "File temporanei: si possono eliminare. Meglio usare «Pulisci file inutili»."),
    ("tmp", Verdict::Safe, "File temporanei: si possono eliminare."),
    ("cache", Verdict::Safe, "Cache: copie di comodo che i programmi ricreano da soli."),
    ("caches", Verdict::Safe, "Cache: copie di comodo che i programmi ricreano da soli."),
    ("code cache", Verdict::Safe, "Cache del browser o di un'app: si ricrea da sola."),
    ("gpucache", Verdict::Safe, "Cache grafica: si ricrea da sola."),
    ("crashdumps", Verdict::Safe, "Rapporti di errore dei programmi: non servono più."),
    ("node_modules", Verdict::Caution, "Librerie di un progetto di programmazione: si riscaricano con «npm install». Eliminale solo se il progetto non ti serve ora."),
    ("target", Verdict::Caution, "Se è in un progetto Rust, sono file compilati che si ricreano. Altrimenti controlla."),
    (".gradle", Verdict::Caution, "Cache di Gradle per programmatori: si riscarica se serve."),
    ("downloads", Verdict::Caution, "La cartella Download: spesso ci sono installer e archivi che non servono più. Guarda «Cosa posso eliminare?»."),
    ("desktop", Verdict::Caution, "Il tuo Desktop: contiene i tuoi file, controlla uno per uno."),
    ("documents", Verdict::Keep, "I tuoi documenti personali: elimina solo quello che riconosci."),
    ("documenti", Verdict::Keep, "I tuoi documenti personali: elimina solo quello che riconosci."),
    ("pictures", Verdict::Caution, "Le tue foto: per i doppioni usa «Foto e video doppi»."),
    ("immagini", Verdict::Caution, "Le tue foto: per i doppioni usa «Foto e video doppi»."),
    ("videos", Verdict::Caution, "I tuoi video: spesso sono i file più grandi. Puoi spostarli su un altro disco."),
    ("video", Verdict::Caution, "I tuoi video: spesso sono i file più grandi. Puoi spostarli su un altro disco."),
    ("steamapps", Verdict::Caution, "Giochi di Steam: disinstallali da Steam, non cancellarli a mano."),
    ("onedrive", Verdict::Caution, "Cartella sincronizzata con OneDrive: se la cancelli qui, sparisce anche online."),
    ("windows.old", Verdict::Safe, "Copia della vecchia versione di Windows: dopo qualche settimana dall'aggiornamento si può eliminare (con Pulizia disco di Windows)."),
    ("$windows.~bt", Verdict::Keep, "File di un aggiornamento di Windows in corso: lascia fare a Windows."),
    ("softwaredistribution", Verdict::Caution, "Aggiornamenti di Windows scaricati: puliscili da «Pulisci file inutili»."),
    ("recovery", Verdict::Keep, "Ripristino di Windows: non toccarla."),
];

const FILES: &[(&str, Verdict, &str)] = &[
    ("pagefile.sys", Verdict::Keep, "Memoria virtuale di Windows: non si può e non si deve eliminare."),
    ("hiberfil.sys", Verdict::Caution, "File dell'ibernazione: si toglie spegnendo l'ibernazione in «Pulisci file inutili»."),
    ("swapfile.sys", Verdict::Keep, "File di sistema di Windows."),
    ("desktop.ini", Verdict::Keep, "Piccolo file di Windows per l'aspetto della cartella: lascialo."),
    ("thumbs.db", Verdict::Safe, "Anteprime delle immagini: si ricreano da sole."),
];

const EXTS: &[(&[&str], Verdict, &str)] = &[
    (&["tmp", "temp", "dmp", "chk", "old"], Verdict::Safe, "File temporaneo o di errore: si può eliminare."),
    (&["log", "etl"], Verdict::Safe, "Registro di un programma: serve solo per trovare errori. Si può eliminare."),
    (&["bak"], Verdict::Caution, "Copia di sicurezza: eliminala se hai già l'originale."),
    (&["exe", "msi", "msix"], Verdict::Caution, "Programma o installer. Se è nei Download e l'hai già installato, non serve più."),
    (&["iso", "img"], Verdict::Caution, "Immagine di un disco (es. installazione di Windows o di un gioco): spesso pesa molto e non serve più."),
    (&["zip", "rar", "7z", "tar", "gz"], Verdict::Caution, "Archivio compresso: se l'hai già estratto, puoi eliminarlo."),
    (&["dll", "sys"], Verdict::Keep, "File di sistema o di un programma: non eliminarlo a mano."),
    (&["mp4", "mkv", "avi", "mov"], Verdict::Caution, "Video: se ti serve ancora, spostalo su un altro disco invece di eliminarlo."),
    (&["jpg", "jpeg", "png", "heic", "raw", "cr2", "nef"], Verdict::Caution, "Foto personale: controlla prima di eliminarla."),
    (&["docx", "xlsx", "pptx", "pdf", "odt"], Verdict::Keep, "Documento personale: elimina solo se sei sicuro."),
];

/// Consiglio per un file o una cartella che esiste su questo computer:
/// prima controlla se è solo nel cloud, poi applica le regole.
pub fn advise_existing(path: &Path, is_dir: bool) -> Advice {
    if !is_dir && crate::cloud::path_is_cloud_only(path) {
        return a(
            Verdict::Keep,
            "È solo su OneDrive: qui c'è solo un segnaposto e non occupa spazio. Eliminarlo non libera nulla e lo toglie anche dal cloud.",
        );
    }
    advise(path, is_dir)
}

/// Consiglio per un file o una cartella.
pub fn advise(path: &Path, is_dir: bool) -> Advice {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if path.parent().is_none() || name.is_empty() {
        return a(Verdict::Keep, "È un intero disco: non si elimina, si libera spazio dentro.");
    }
    let full = path.to_string_lossy().to_lowercase().replace('/', "\\");
    if is_dir {
        if let Some((_, v, t)) = FOLDERS.iter().find(|(n, _, _)| *n == name) {
            return a(*v, t);
        }
    } else {
        if let Some((_, v, t)) = FILES.iter().find(|(n, _, _)| *n == name) {
            return a(*v, t);
        }
        if name.starts_with("thumbcache_") {
            return a(Verdict::Safe, "Cache delle miniature di Windows: si ricrea da sola.");
        }
    }
    // Dentro zone delicate
    if full.contains("\\windows\\") && !full.contains("\\windows\\temp") {
        return a(Verdict::Keep, "È dentro la cartella di Windows: non toccarlo.");
    }
    if full.contains("\\program files") {
        return a(Verdict::Keep, "Fa parte di un programma installato: per toglierlo disinstalla il programma.");
    }
    if full.contains("\\temp\\") || full.contains("\\cache\\") || full.contains("\\cache2\\") {
        return a(Verdict::Safe, "Si trova in una cartella temporanea o di cache: si può eliminare.");
    }
    if !is_dir {
        if let Some(ext) = extension(&name) {
            if let Some((_, v, t)) = EXTS.iter().find(|(e, _, _)| e.contains(&ext.as_str())) {
                return a(*v, t);
            }
        }
    }
    a(Verdict::Unknown, "Non lo conosco: se non sai cos'è, meglio non eliminarlo. Puoi spostarlo su un altro disco.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abs;

    #[test]
    fn known_cases() {
        assert_eq!(advise(&abs("/Windows"), true).verdict, Verdict::Keep);
        assert_eq!(advise(&abs("/Windows/System32/x.dll"), false).verdict, Verdict::Keep);
        assert_eq!(advise(&abs("/Windows/Temp"), true).verdict, Verdict::Safe);
        assert_eq!(advise(&abs("/Users/s/Downloads/setup.exe"), false).verdict, Verdict::Caution);
        assert_eq!(advise(&abs("/Users/s/progetto/node_modules"), true).verdict, Verdict::Caution);
        assert_eq!(advise(&abs("/pagefile.sys"), false).verdict, Verdict::Keep);
        assert_eq!(advise(&abs("/Users/s/qualcosa.xyz"), false).verdict, Verdict::Unknown);
        assert_eq!(advise(&abs("/Users/s/AppData/Local/Temp/a.bin"), false).verdict, Verdict::Safe);
    }
}
