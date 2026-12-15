// Interfaccia provvisoria di SpazioLibero: serve a provare le funzioni.
// La grafica definitiva arriverà dopo.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Drive = { path: string; label: string; total: number; free: number; kind: string; file_system: string };
type Item = { name: string; path: string; size: number; is_dir: boolean; modified: number; files: number; category: string; share: number; unreadable: boolean };
type CacheReport = { id: string; name: string; description: string; safety: "safe" | "caution"; needs_admin: boolean; close_app: string | null; size: number; files: number; found: boolean };
type CleanResult = { id: string; freed: number; deleted_files: number; skipped_files: number };
type Suggestion = { kind: string; path: string; size: number; modified: number; category: string; reason: string; group: number | null };
type DeleteOutcome = { path: string; ok: boolean; message: string };

const app = document.querySelector<HTMLElement>("#app")!;
const ICONS: Record<string, string> = {
  folder: "📁", video: "🎬", image: "🖼️", audio: "🎵", document: "📄",
  archive: "🗜️", app: "⚙️", temp: "🧹", other: "📦",
};
const KINDS: Record<string, string> = {
  old_download: "Installer vecchi in Download", large_file: "File molto grandi",
  old_file: "File vecchi e pesanti", duplicate: "Copie identiche",
};

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
function human(b: number): string {
  if (b >= 1e12) return (b / 1e12).toFixed(2) + " TB";
  if (b >= 1e9) return (b / 1e9).toFixed(1) + " GB";
  if (b >= 1e6) return (b / 1e6).toFixed(0) + " MB";
  if (b >= 1e3) return (b / 1e3).toFixed(0) + " KB";
  return b + " B";
}
const date = (s: number) => (s ? new Date(s * 1000).toLocaleDateString("it-IT") : "?");
function toast(msg: string) {
  const t = document.querySelector<HTMLElement>("#toast")!;
  t.textContent = msg; t.hidden = false;
  setTimeout(() => (t.hidden = true), 5000);
}

// ---------- stato ----------
let scannedRoot: string | null = null;
let currentDir: string | null = null;
let scanning = false;
const selected = new Set<string>();

// ---------- Dischi ----------
async function showDrives() {
  if (scanning) return showScanning(0, 0);
  if (scannedRoot && currentDir) return showDir(currentDir);
  const drives = await invoke<Drive[]>("list_drives");
  const kind: Record<string, string> = { fixed: "Disco interno", removable: "Rimovibile (USB)", network: "Rete", cdrom: "CD/DVD", unknown: "" };
  app.innerHTML = `<h2>Scegli un disco da analizzare</h2><div class="drives">${drives.map((d) => {
    const used = d.total - d.free, pct = d.total ? (used / d.total) * 100 : 0;
    return `<div class="card" data-path="${esc(d.path)}">
      <div style="font-size:28px">${d.kind === "removable" ? "🔌" : "💽"}</div>
      <strong>${esc(d.label || "Disco")} (${esc(d.path)})</strong>
      <div class="muted">${kind[d.kind] ?? ""} ${esc(d.file_system)}</div>
      <div class="bar ${pct > 90 ? "full" : ""}"><div style="width:${pct}%"></div></div>
      <div>${human(d.free)} liberi su ${human(d.total)}</div></div>`;
  }).join("")}</div>
  <div class="toolbar"><span class="muted">Oppure una cartella:</span><input id="custom" placeholder="C:\\Users\\..." size="40"><button id="go">Analizza</button></div>`;
  app.querySelectorAll<HTMLElement>(".card").forEach((c) => (c.onclick = () => startScan(c.dataset.path!)));
  app.querySelector<HTMLButtonElement>("#go")!.onclick = () => {
    const v = app.querySelector<HTMLInputElement>("#custom")!.value.trim();
    if (v) startScan(v);
  };
}

async function startScan(path: string) {
  try {
    await invoke("start_scan", { path });
    scanning = true; selected.clear();
    showScanning(0, 0);
  } catch (e) { toast(String(e)); }
}

function showScanning(files: number, bytes: number) {
  if (current !== "dischi") return;
  app.innerHTML = `<h2>Analisi in corso…</h2>
    <p>${files.toLocaleString("it-IT")} file trovati, ${human(bytes)}</p>
    <button id="stop">Annulla</button>`;
  app.querySelector<HTMLButtonElement>("#stop")!.onclick = () => invoke("cancel_scan");
}

listen<{ files: number; bytes: number }>("scan-progress", (e) => {
  if (scanning) showScanning(e.payload.files, e.payload.bytes);
});
listen<{ root: string; size: number; files: number; seconds: number; cancelled: boolean }>("scan-done", (e) => {
  scanning = false;
  if (e.payload.cancelled) { scannedRoot = currentDir = null; showDrives(); return; }
  scannedRoot = currentDir = e.payload.root;
  toast(`Analisi completata: ${e.payload.files.toLocaleString("it-IT")} file, ${human(e.payload.size)} in ${e.payload.seconds.toFixed(1)} s`);
  if (current === "dischi") showDir(e.payload.root);
});

function crumbs(dir: string): string {
  const root = scannedRoot!;
  const rest = dir.slice(root.length).split(/[\\/]/).filter(Boolean);
  let acc = root;
  const parts = [`<a data-dir="${esc(root)}">${esc(root)}</a>`];
  for (const r of rest) {
    acc = acc.replace(/[\\/]$/, "") + "\\" + r;
    parts.push(`<a data-dir="${esc(acc)}">${esc(r)}</a>`);
  }
  return `<div class="crumbs"><button id="newscan">↩ Altro disco</button> ${parts.join(" › ")}</div>`;
}

async function showDir(dir: string) {
  currentDir = dir;
  let items: Item[];
  try { items = await invoke<Item[]>("list_dir", { path: dir }); }
  catch (e) { toast(String(e)); return; }
  const total = items.reduce((a, i) => a + i.size, 0);
  app.innerHTML = `${crumbs(dir)}
    <div class="toolbar"><strong>${human(total)}</strong><span class="muted">${items.length} elementi, dal più pesante</span>
    <span style="flex:1"></span><span id="trashbox"></span></div>
    <div class="grid">${items.slice(0, 500).map((i) => `
      <div class="tile ${i.is_dir ? "dir" : ""} ${selected.has(i.path) ? "sel" : ""}" data-path="${esc(i.path)}" data-dir="${i.is_dir}" title="${esc(i.path)}">
        <input type="checkbox" ${selected.has(i.path) ? "checked" : ""} title="Seleziona per eliminare">
        <div class="ic">${i.unreadable ? "🔒" : ICONS[i.category] ?? "📦"}</div>
        <div class="nm">${esc(i.name)}</div>
        <div class="sz">${human(i.size)}</div>
        <div class="pc">${(i.share * 100).toFixed(1)}%${i.is_dir ? ` · ${i.files.toLocaleString("it-IT")} file` : ""}</div>
      </div>`).join("")}</div>
    ${items.length > 500 ? `<p class="muted">Mostrati i 500 elementi più grandi su ${items.length}.</p>` : ""}`;
  app.querySelector<HTMLButtonElement>("#newscan")!.onclick = () => { scannedRoot = currentDir = null; selected.clear(); showDrives(); };
  app.querySelectorAll<HTMLElement>(".crumbs a").forEach((a) => (a.onclick = () => showDir(a.dataset.dir!)));
  app.querySelectorAll<HTMLElement>(".tile").forEach((t) => {
    const cb = t.querySelector("input")!;
    cb.onclick = (ev) => { ev.stopPropagation(); toggle(t.dataset.path!, cb.checked); t.classList.toggle("sel", cb.checked); };
    if (t.dataset.dir === "true") t.onclick = () => showDir(t.dataset.path!);
  });
  renderTrashBox(() => showDir(dir));
}

function toggle(path: string, on: boolean) {
  on ? selected.add(path) : selected.delete(path);
  renderTrashBox(() => currentDir && showDir(currentDir));
}

/** Pulsante "Sposta nel Cestino" con conferma in due passaggi. */
function renderTrashBox(after: () => void) {
  const box = document.querySelector<HTMLElement>("#trashbox");
  if (!box) return;
  if (selected.size === 0) { box.innerHTML = ""; return; }
  box.innerHTML = `<button class="danger" id="trash">🗑️ Sposta nel Cestino (${selected.size})</button>`;
  box.querySelector<HTMLButtonElement>("#trash")!.onclick = () => {
    box.innerHTML = `Spostare ${selected.size} elementi nel Cestino? <button class="danger" id="yes">Sì</button> <button id="no">No</button>`;
    box.querySelector<HTMLButtonElement>("#no")!.onclick = () => renderTrashBox(after);
    box.querySelector<HTMLButtonElement>("#yes")!.onclick = async () => {
      const out = await invoke<DeleteOutcome[]>("move_to_trash", { paths: [...selected] });
      selected.clear();
      const ok = out.filter((o) => o.ok).length;
      const bad = out.filter((o) => !o.ok);
      toast(`${ok} spostati nel Cestino.` + (bad.length ? ` ${bad.length} non spostati: ${bad[0].message}` : ""));
      after();
    };
  };
}

// ---------- Pulizia cache ----------
async function showCleaner() {
  app.innerHTML = `<h2>Pulizia cache</h2><p>Misuro le cache… (non elimino nulla)</p>`;
  const reports = (await invoke<CacheReport[]>("cache_report")).filter((r) => r.found);
  const total = reports.reduce((a, r) => a + r.size, 0);
  app.innerHTML = `<h2>Pulizia cache</h2>
    <p>Puoi liberare fino a <strong>${human(total)}</strong>. Le voci verdi sono sicure; le gialle hanno un piccolo effetto (spiegato sotto).
    Le cache si eliminano definitivamente, perché i programmi le ricreano da soli.</p>
    <table><tr><th></th><th>Cosa</th><th class="num">Spazio</th></tr>
    ${reports.map((r) => `<tr>
      <td><input type="checkbox" data-id="${r.id}" ${r.safety === "safe" && r.size > 0 ? "checked" : ""} ${r.size === 0 ? "disabled" : ""}></td>
      <td><span class="${r.safety}">●</span> <strong>${esc(r.name)}</strong><div class="muted">${esc(r.description)}
        ${r.close_app ? ` Chiudi ${esc(r.close_app)} prima di pulire.` : ""}${r.needs_admin ? " Richiede l'amministratore per pulire tutto." : ""}</div></td>
      <td class="num">${human(r.size)}<div class="muted">${r.files.toLocaleString("it-IT")} file</div></td></tr>`).join("")}
    </table>
    <div class="toolbar"><button class="primary" id="clean">🧹 Pulisci le voci selezionate</button><button id="remeasure">Rimisura</button></div>`;
  app.querySelector<HTMLButtonElement>("#remeasure")!.onclick = showCleaner;
  app.querySelector<HTMLButtonElement>("#clean")!.onclick = async () => {
    const ids = [...app.querySelectorAll<HTMLInputElement>("input[data-id]:checked")].map((i) => i.dataset.id!);
    if (!ids.length) return toast("Nessuna voce selezionata");
    app.querySelector<HTMLButtonElement>("#clean")!.disabled = true;
    const res = await invoke<CleanResult[]>("clean_caches", { ids });
    const freed = res.reduce((a, r) => a + r.freed, 0);
    const skipped = res.reduce((a, r) => a + r.skipped_files, 0);
    toast(`Liberati ${human(freed)}.` + (skipped ? ` ${skipped} file saltati perché in uso o protetti.` : ""));
    showCleaner();
  };
}

// ---------- Suggerimenti ----------
async function showSuggestions() {
  if (!scannedRoot) {
    app.innerHTML = `<h2>Suggerimenti</h2><p>Prima analizza un disco dalla scheda <strong>Dischi</strong>.</p>`;
    return;
  }
  app.innerHTML = `<h2>Suggerimenti</h2><p>Cerco file grandi, vecchi e copie identiche… (le copie richiedono qualche secondo in più)</p>`;
  let list: Suggestion[];
  try { list = await invoke<Suggestion[]>("suggestions"); } catch (e) { app.innerHTML = esc(String(e)); return; }
  const groups = Object.keys(KINDS).map((k) => [k, list.filter((s) => s.kind === k)] as const).filter(([, v]) => v.length);
  app.innerHTML = `<h2>Suggerimenti per ${esc(scannedRoot)}</h2>
    <p class="muted">Niente viene eliminato senza la tua conferma, e tutto va nel Cestino. File di sistema e programmi sono esclusi.</p>
    <div class="toolbar"><span id="trashbox"></span></div>
    ${groups.length ? "" : "<p>Nessun suggerimento: il disco è in ordine 👍</p>"}
    ${groups.map(([k, v]) => `<h3>${KINDS[k]} — ${human(v.reduce((a, s) => a + s.size, 0))}</h3>
      <table>${v.map((s) => `<tr>
        <td><input type="checkbox" data-path="${esc(s.path)}" ${selected.has(s.path) ? "checked" : ""}></td>
        <td>${ICONS[s.category] ?? "📦"} ${esc(s.path)}<div class="muted">${esc(s.reason)} · modificato il ${date(s.modified)}</div></td>
        <td class="num">${human(s.size)}</td></tr>`).join("")}</table>`).join("")}`;
  app.querySelectorAll<HTMLInputElement>("input[data-path]").forEach((cb) => {
    cb.onclick = () => { cb.checked ? selected.add(cb.dataset.path!) : selected.delete(cb.dataset.path!); renderTrashBox(showSuggestions); };
  });
  renderTrashBox(showSuggestions);
}

// ---------- schede ----------
let current = "dischi";
const views: Record<string, () => void> = { dischi: showDrives, pulizia: showCleaner, suggerimenti: showSuggestions };
document.querySelectorAll<HTMLButtonElement>("nav button").forEach((b) => {
  b.onclick = () => {
    current = b.dataset.tab!;
    document.querySelectorAll("nav button").forEach((x) => x.classList.toggle("active", x === b));
    views[current]();
  };
});
showDrives();
