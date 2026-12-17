# SpazioLibero

Programma per Windows che mostra cosa occupa spazio sui dischi (anche USB ed esterni),
pulisce le cache in sicurezza e suggerisce cosa eliminare.

© 2026 Simone (frassasimo). **Tutti i diritti riservati.** Il programma è gratuito per uso
personale; il codice è visibile solo per consultazione e non si può copiare né riutilizzare
(vedi [LICENSE](LICENSE)).

## Funzioni
- **Dischi**: elenco unità con spazio libero; analisi di un disco o di una cartella;
  vista a icone ordinata dal più pesante, con percentuali e navigazione.
- **Pulizia cache**: misura prima, pulisce solo un elenco fisso di cartelle note
  (Temp, cache di Chrome/Edge/Brave/Firefox, miniature, rapporti di errore,
  Windows Update, ottimizzazione recapito, shader DirectX, npm/pip).
  Semaforo verde (sicuro) / giallo (piccolo effetto).
- **Suggerimenti**: installer vecchi in Download, file oltre 1 GB, file oltre 100 MB
  non modificati da un anno, copie identiche (confronto del contenuto con BLAKE3).

## Sicurezza
- I file dell'utente vanno **sempre nel Cestino**, dopo conferma.
- Mai proposti né eliminabili: cartella Windows, Programmi, ProgramData, AppData
  (solo tramite Pulizia), radici dei dischi, cartella utente, file di sistema.
- La pulizia cache elimina solo il contenuto delle cartelle dell'elenco e non segue
  collegamenti né giunzioni.

## Struttura
- `crates/spazio-core` — motore in Rust, senza interfaccia, con test automatici.
- `src-tauri` — collegamento tra motore e interfaccia (Tauri 2).
- `src`, `index.html` — interfaccia (TypeScript).

## Ottenere il programma
Scarica l'ultima versione dalla pagina **Releases** (file `…_x64-setup.exe`). L'app si
aggiorna da sola: controlla l'impronta SHA-256 pubblicata con ogni installer prima di
installarlo.

## Sviluppo
Servono Node 22, Rust stabile e (su Windows) Visual Studio Build Tools.
```
npm install
npm run tauri dev                                        # avvia
cargo test --manifest-path crates/spazio-core/Cargo.toml # test del motore
```
