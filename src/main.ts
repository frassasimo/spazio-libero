// Interfaccia di SpazioLibero (tema scuro).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Drive = { path: string; label: string; total: number; free: number; kind: string; file_system: string; media: string };
const MEDIA: Record<string, string> = { ssd: "SSD", hdd: "Disco meccanico (HDD)", usb: "Esterno USB", sd: "Scheda SD", unknown: "" };
const mediaLabel = (d?: Drive) => (d ? MEDIA[d.media] || (d.kind === "removable" ? "Esterno" : d.kind === "network" ? "Rete" : "") : "");
type Item = { name: string; path: string; size: number; on_disk: number; cloud_bytes: number; is_dir: boolean; modified: number; files: number; category: string; share: number; unreadable: boolean };
type ScanInfo = { root: string; size: number; files: number };
type CacheReport = { id: string; name: string; description: string; safety: "safe" | "caution"; needs_admin: boolean; close_app: string | null; size: number; files: number; found: boolean; running?: boolean };
type CleanResult = { id: string; freed: number; deleted_files: number; skipped_files: number; in_bin: number; blocked?: string | null };
type Suggestion = { kind: string; path: string; size: number; modified: number; category: string; reason: string; group: number | null };
type DeleteOutcome = { path: string; ok: boolean; message: string };

const app = document.querySelector<HTMLElement>("#app")!;

// Icona e colore per categoria
const CAT: Record<string, { ic: string; color: string; label: string }> = {
  folder: { ic: "📁", color: "#38bdf8", label: "Cartelle" },
  video: { ic: "🎬", color: "#f472b6", label: "Video" },
  image: { ic: "🖼️", color: "#a78bfa", label: "Foto" },
  audio: { ic: "🎵", color: "#fb923c", label: "Musica" },
  document: { ic: "📄", color: "#4ade80", label: "Documenti" },
  archive: { ic: "🗜️", color: "#facc15", label: "Archivi" },
  app: { ic: "⚙️", color: "#60a5fa", label: "Programmi" },
  temp: { ic: "🧹", color: "#f87171", label: "Temporanei" },
  other: { ic: "📦", color: "#94a3b8", label: "Altri file" },
};
const cat = (c: string) => CAT[c] ?? CAT.other;
const KINDS: Record<string, string> = {
  old_download: "📥 Installer vecchi in Download", large_file: "🐘 File molto grandi",
  old_file: "🕸️ File vecchi e pesanti", duplicate: "👯 Copie identiche",
};

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
function human(b: number): string {
  if (b >= 1e12) return (b / 1e12).toFixed(2) + " TB";
  if (b >= 1e9) return (b / 1e9).toFixed(1) + " GB";
  if (b >= 1e6) return (b / 1e6).toFixed(0) + " MB";
  if (b >= 1e3) return (b / 1e3).toFixed(0) + " KB";
  return b + " B";
}
const num = (n: number) => n.toLocaleString("it-IT");
/** I GB in cose concrete: "circa 430 foto" o "circa 12 film in HD". */
function concrete(b: number): string {
  if (b < 50e6) return "";
  if (b < 20e9) return `circa ${num(Math.max(10, Math.round(b / 3.5e6 / 10) * 10))} foto del telefono`;
  return `circa ${num(Math.round(b / 4e9))} film in HD`;
}
const date = (s: number) => (s ? new Date(s * 1000).toLocaleDateString("it-IT") : "?");
const norm = (p: string) => p.replace(/[\\/]+$/, "").toLowerCase();
function toast(msg: string) {
  const t = document.querySelector<HTMLElement>("#toast")!;
  t.textContent = msg; t.hidden = false;
  clearTimeout((toast as any).h);
  (toast as any).h = setTimeout(() => (t.hidden = true), 5000);
}

// ---------- stato ----------
let current = "panoramica";
let drives: Drive[] = [];
let scans: ScanInfo[] = [];                 // analisi in memoria
let scanning: string | null = null;         // radice in analisi
let progress = { files: 0, bytes: 0 };
type SearchQuery = { text?: string; category?: string; min_size?: number; older_days?: number; downloads?: boolean; folders?: boolean; limit?: number };
let view: { kind: "home" } | { kind: "scan" } | { kind: "dir"; dir: string } | { kind: "search"; dir: string; query: SearchQuery; title: string } = { kind: "home" };
const history: string[] = [];               // cartelle visitate, per "Indietro"
const lastDir = new Map<string, string>();  // ultima cartella aperta per ogni disco
const selected = new Set<string>();
const trashed = new Set<string>();      // file già spostati nel Cestino
let odRoots: string[] = [];             // cartelle di OneDrive
invoke<string[]>("onedrive_roots").then((r) => (odRoots = r ?? [])).catch(() => {});

const scanFor = (path: string) => scans.find((s) => norm(s.root) === norm(path));
const rootOf = (dir: string) =>
  scans.filter((s) => norm(dir) === norm(s.root) || norm(dir).startsWith(norm(s.root) + "\\") || norm(dir).startsWith(norm(s.root) + "/"))
    .sort((a, b) => b.root.length - a.root.length)[0]?.root;

async function refreshScans() {
  scans = await invoke<ScanInfo[]>("scanned");
  scanning = await invoke<string | null>("scanning");
  updateSideStatus();
}
function updateSideStatus() {
  const el = document.querySelector<HTMLElement>("#scanstatus")!;
  el.innerHTML = scanning ? `<span style="color:var(--sky)">● Analisi di ${esc(scanning)}…</span>` : "";
}

// ---------- Panoramica ----------
function donut(pct: number, size: number, full: boolean, id: string): string {
  const r = size / 2 - 12, c = 2 * Math.PI * r;
  const grad = full ? ["#fbbf24", "#f87171"] : ["#7dd3fc", "#a78bfa"];
  return `<svg width="${size}" height="${size}" viewBox="0 0 ${size} ${size}" class="donut">
    <defs><linearGradient id="g${id}" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="${grad[0]}"/><stop offset="1" stop-color="${grad[1]}"/></linearGradient></defs>
    <circle cx="${size / 2}" cy="${size / 2}" r="${r}" fill="none" stroke="#0b1020" stroke-width="16"/>
    <circle cx="${size / 2}" cy="${size / 2}" r="${r}" fill="none" stroke="url(#g${id})" stroke-width="16" stroke-linecap="round"
      stroke-dasharray="${c}" stroke-dashoffset="${c}" data-to="${c * (1 - pct / 100)}" transform="rotate(-90 ${size / 2} ${size / 2})" class="arc"/>
    <text x="50%" y="50%" text-anchor="middle" class="dn-pct">${pct.toFixed(0)}%</text>
    <text x="50%" y="63%" text-anchor="middle" class="dn-sub">occupato</text></svg>`;
}

type Forecast = { drive: string; free: number; total: number; change: number; change_days: number; per_day: number; days_left: number | null };
function whenText(days: number): string {
  const d = Math.max(1, Math.round(days));
  if (d < 14) return `tra circa ${d} ${d === 1 ? "giorno" : "giorni"}`;
  if (d < 60) return `tra circa ${Math.round(days / 7)} settimane`;
  return `tra circa ${Math.round(days / 30)} mesi`;
}
function forecastHtml(f?: Forecast): string {
  if (!f || f.change_days < 1) return "";
  const days = Math.round(f.change_days);
  const ch = Math.abs(f.change) < 200e6 ? `stabile negli ultimi ${days} giorni` : `${f.change > 0 ? "+" : "−"}${human(Math.abs(f.change))} negli ultimi ${days} giorni`;
  const warn = f.days_left !== null && f.days_left <= 60;
  return `<div class="fc ${warn ? "warn" : ""}">${f.change > 200e6 ? "📈" : f.change < -200e6 ? "📉" : "➖"} ${ch}${f.days_left !== null ? `<br><b>A questo ritmo è pieno ${whenText(f.days_left)}</b> <span class="muted">(stima)</span>` : ""}</div>`;
}

async function showOverview() {
  drives = await invoke<Drive[]>("list_drives");
  await refreshScans();
  const fcs = await invoke<Forecast[]>("forecasts").catch(() => [] as Forecast[]);
  const freedAll = await invoke<{ total: number; since: number }>("freed_total").catch(() => ({ total: 0, since: 0 }));
  if (current !== "panoramica") return;
  const total = drives.reduce((a, d) => a + d.total, 0), free = drives.reduce((a, d) => a + d.free, 0);
  const used = total - free, pct = total ? (used / total) * 100 : 0;
  const kind: Record<string, string> = { fixed: "Disco interno", removable: "USB / esterno", network: "Rete", cdrom: "CD/DVD", unknown: "" };
  app.innerHTML = `<h2>Ciao! Ecco i tuoi dischi</h2><div class="sub">Quanto spazio è occupato su ogni memoria collegata al computer. Clicca un disco per vedere cosa c'è dentro.</div>
    <div class="hero overview">
      ${donut(pct, 170, pct > 90, "all")}
      <div><div class="muted">Tutte le memorie insieme</div><div class="bignum">${human(free)} liberi</div>
        <div class="muted" style="font-size:13px">${human(used)} occupati su ${human(total)} · ${drives.length} ${drives.length === 1 ? "disco" : "dischi"}</div>
        <div class="toolbar"><button class="btn primary" id="toclean">🎯 Libera spazio subito</button><button class="btn" id="tosugg">💡 Cosa posso eliminare?</button></div></div>
      ${freedAll.total >= 1e6 ? `<div class="freedbox"><div class="muted">Hai liberato</div><div class="bignum">${human(freedAll.total)}</div>
        <div class="muted">da quando usi SpazioLibero${freedAll.since ? ` (dal ${date(freedAll.since)})` : ""}${concrete(freedAll.total) ? `<br>= ${concrete(freedAll.total)}` : ""}</div></div>` : ""}
    </div>
    <div class="donuts">${drives.map((d, i) => {
      const u = d.total - d.free, p = d.total ? (u / d.total) * 100 : 0;
      return `<div class="dcard" data-path="${esc(d.path)}">
        ${donut(p, 140, p > 90, String(i))}
        <div class="name">${d.kind === "removable" ? "🔌" : d.kind === "network" ? "🌐" : "💽"} ${esc(d.label || "Disco locale")} (${esc(d.path.replace(/\\$/, ""))})</div>
        <div class="muted">${mediaLabel(d) || kind[d.kind] || ""}</div>
        <div class="legend2"><span><i style="background:#a78bfa"></i>Occupato ${human(u)}</span><span><i style="background:#26325c"></i>Libero ${human(d.free)}</span></div>
        ${p > 90 ? `<div class="warn">⚠️ Quasi pieno${d.media === "ssd" ? `<div class="hnote">Oltre il 90% un SSD scrive i file grandi anche a metà velocità.</div>` : ""}</div>` : ""}
        <div class="hslot" data-h="${esc(d.path)}">${healthLine(d.path)}</div>
        ${forecastHtml(fcs.find((f) => norm(f.drive) === norm(d.path)))}
        ${(fcs.find((f) => norm(f.drive) === norm(d.path))?.change ?? 0) > 1e9 ? `<button class="btn grew" data-grew="${esc(d.path)}">Cosa è cresciuto?</button>` : ""}
      </div>`;
    }).join("")}</div>`;
  requestAnimationFrame(() => requestAnimationFrame(() =>
    app.querySelectorAll<SVGCircleElement>(".arc").forEach((a) => a.setAttribute("stroke-dashoffset", a.dataset.to!))));
  app.querySelectorAll<HTMLElement>(".dcard").forEach((c) => (c.onclick = () => { goTab("dischi"); openDrive(c.dataset.path!); }));
  app.querySelectorAll<HTMLButtonElement>("[data-grew]").forEach((b) => (b.onclick = (e) => {
    e.stopPropagation();
    goTab("dischi");
    const path = b.dataset.grew!;
    // con un'analisi già fatta mostro subito i confronti; altrimenti la rifaccio
    if (scanFor(path)) { history.length = 0; showDir(scanFor(path)!.root, false); } else startScan(path);
  }));
  app.querySelector<HTMLButtonElement>("#toclean")!.onclick = () => goTab("piano", true);
  if (!healthList) loadHealth().then(() => {
    if (current !== "panoramica") return;
    app.querySelectorAll<HTMLElement>(".hslot").forEach((el) => (el.innerHTML = healthLine(el.dataset.h!)));
  });
  app.querySelector<HTMLButtonElement>("#tosugg")!.onclick = () => goTab("suggerimenti", true);
}

// ---------- Salute dei dischi (idea 15) ----------
type DiskHealth = { number: number; name: string; media: string; bus: string; size: number; drives: string[]; wear: number | null; temp: number | null; hours: number | null; errors: number | null; verdict: "ok" | "warn" | "bad" | "unknown"; basic: boolean; notes: string[] };
let healthList: DiskHealth[] | null = null;
let healthLoading: Promise<DiskHealth[]> | null = null;
function loadHealth(): Promise<DiskHealth[]> {
  if (healthList) return Promise.resolve(healthList);
  healthLoading ??= invoke<DiskHealth[]>("disk_health").catch(() => [] as DiskHealth[]).then((h) => (healthList = h));
  return healthLoading;
}
const RANK: Record<string, number> = { bad: 3, warn: 2, ok: 1, unknown: 0 };
function healthFor(drive: string): DiskHealth | undefined {
  return (healthList ?? []).filter((h) => h.drives.some((d) => norm(d) === norm(drive))).sort((a, b) => RANK[b.verdict] - RANK[a.verdict])[0];
}
/** Riga "Salute" per un disco: giudizio, usura, temperatura, ore di accensione. */
function healthLine(drive: string): string {
  const h = healthFor(drive);
  if (!h) return "";
  const label = { ok: "buona", warn: "da controllare", bad: "a rischio", unknown: "non disponibile" }[h.verdict];
  const bits = [h.wear !== null ? `usura ${h.wear}%` : "", h.temp !== null ? `${h.temp}&nbsp;°C` : "", h.hours !== null ? `${num(Math.round(h.hours / 24))} giorni acceso` : ""].filter(Boolean);
  const tip = [h.name, ...h.notes].filter(Boolean).join("\n");
  return `<div class="health ${h.verdict}" title="${esc(tip)}">🩺 Salute ${label}${bits.length ? ` · ${bits.join(" · ")}` : ""}
    ${h.verdict === "warn" || h.verdict === "bad" ? `<div class="hnote">${esc(h.notes[0] ?? "")}</div>` : ""}</div>`;
}
/** Avviso prima di spostare file su un disco con problemi ("" se va bene o non si sa). */
function healthWarning(drive: string): string {
  const h = healthFor(drive);
  return h && (h.verdict === "warn" || h.verdict === "bad") ? h.notes[0] ?? "Questo disco ha dei problemi." : "";
}

// ---------- Dischi ----------
async function showHome() {
  view = { kind: "home" };
  drives = await invoke<Drive[]>("list_drives");
  await refreshScans();
  const kind: Record<string, string> = { fixed: "Disco interno", removable: "USB / esterno", network: "Rete", cdrom: "CD/DVD", unknown: "" };
  const custom = scans.filter((s) => !drives.some((d) => norm(d.path) === norm(s.root)));
  app.innerHTML = `<h2>Esplora i dischi</h2><div class="sub">Scegli un disco: ti mostro cartelle e file dal più pesante al più leggero. Le analisi restano in memoria: puoi tornare quando vuoi senza ricalcolare.</div>
  <div class="drives">${drives.map((d) => {
    const used = d.total - d.free, pct = d.total ? (used / d.total) * 100 : 0;
    const done = scanFor(d.path), running = scanning && norm(scanning) === norm(d.path);
    return `<div class="drive" data-path="${esc(d.path)}">
      ${running ? `<span class="badge run">● analisi…</span>` : done ? `<span class="badge">✓ analizzato</span>` : ""}
      <div class="top"><div class="ico">${d.kind === "removable" ? "🔌" : d.kind === "network" ? "🌐" : "💽"}</div>
        <div><div class="name">${esc(d.label || "Disco locale")} (${esc(d.path.replace(/\\$/, ""))})</div>
        <div class="muted">${mediaLabel(d) || kind[d.kind] || ""} · ${esc(d.file_system)}</div></div></div>
      <div class="usage ${pct > 90 ? "full" : ""}"><div style="width:${pct}%"></div></div>
      <div class="usage-row"><span>${human(used)} usati</span><span><b style="color:var(--text)">${human(d.free)}</b> liberi di ${human(d.total)}</span></div>
      ${done ? `<div class="actions"><button class="btn primary" data-open>Apri</button><button class="btn" data-rescan>↻ Rianalizza</button></div>` : ""}
    </div>`;
  }).join("")}
  ${custom.map((s) => `<div class="drive" data-path="${esc(s.root)}"><span class="badge">✓ analizzato</span>
      <div class="top"><div class="ico">📁</div><div><div class="name" style="overflow-wrap:anywhere">${esc(s.root)}</div>
      <div class="muted">${human(s.size)} · ${num(s.files)} file</div></div></div>
      <div class="actions"><button class="btn primary" data-open>Apri</button><button class="btn" data-rescan>↻ Rianalizza</button></div></div>`).join("")}
  </div>
  <div class="toolbar" style="margin-top:22px"><span class="muted">Oppure analizza una cartella:</span>
    <input type="text" id="custom" placeholder="C:\\Users\\..." size="40"><button class="btn" id="go">Analizza</button></div>
  <div id="dirdupes" style="margin-top:26px"></div>
  <div id="kfolders" style="margin-top:26px"></div>`;
  renderDirDupes();
  renderKnownFolders();

  app.querySelectorAll<HTMLElement>(".drive").forEach((c) => {
    const path = c.dataset.path!;
    c.onclick = () => openDrive(path);
    c.querySelector<HTMLElement>("[data-rescan]")?.addEventListener("click", (e) => { e.stopPropagation(); startScan(path); });
  });
  app.querySelector<HTMLButtonElement>("#go")!.onclick = () => {
    const v = app.querySelector<HTMLInputElement>("#custom")!.value.trim();
    if (v) openDrive(v);
  };
}

function openDrive(path: string) {
  if (scanning && norm(scanning) === norm(path)) return showScan();
  const s = scanFor(path);
  if (s) { history.length = 0; return showDir(lastDir.get(norm(s.root)) ?? s.root, false); }
  startScan(path);
}

async function startScan(path: string) {
  try {
    await invoke("start_scan", { path });
    scanning = path; progress = { files: 0, bytes: 0 };
    updateSideStatus();
    showScan();
  } catch (e) { toast(String(e)); }
}

let isAdminCached = false;
invoke<boolean>("is_admin").then((a) => (isAdminCached = a)).catch(() => {});

// Cosa sta cambiando adesso (dopo un'analisi lampo): banner in alto
listen<{ drive: string; bytes: number; seconds: number; folder: string }>("disk-activity", (e) => {
  const a = e.payload;
  let el = document.querySelector<HTMLElement>("#activity");
  if (!el) { el = document.createElement("div"); el.id = "activity"; document.body.appendChild(el); }
  const mins = Math.max(1, Math.round(a.seconds / 60));
  el.innerHTML = `<span>⚡ Su <b>${esc(a.drive.replace(/\\$/, ""))}</b> qualcosa sta scrivendo: <b>+${human(a.bytes)}</b> negli ultimi ${mins} ${mins === 1 ? "minuto" : "minuti"}${a.folder ? `, soprattutto in <b>${esc(a.folder)}</b>` : ""}.</span>
    <button class="btn" id="actre" style="white-space:nowrap">↻ Aggiorna l'analisi</button><button class="bot-x" id="actx" title="Chiudi">✕</button>`;
  el.querySelector<HTMLButtonElement>("#actre")!.onclick = () => { el!.remove(); goTab("dischi"); startScan(a.drive); };
  el.querySelector<HTMLButtonElement>("#actx")!.onclick = () => el!.remove();
  clearTimeout((el as any).t);
  (el as any).t = setTimeout(() => el?.remove(), 90_000);
});

function showScan() {
  view = { kind: "scan" };
  if (!scanning) return showHome();

  const d = drives.find((x) => norm(x.path) === norm(scanning!));
  const used = d ? d.total - d.free : 0;
  const pct = used ? Math.min(99, (progress.bytes / used) * 100) : 0;
  app.innerHTML = `<h2>Analisi di ${esc(scanning)}</h2><div class="sub">Puoi tornare ai dischi: l'analisi continua in sottofondo.</div>
    <div class="scanbox">
      <div class="bignum">${used ? pct.toFixed(0) + "%" : human(progress.bytes)}</div>
      <div class="loader ${used ? "" : "indet"}"><div style="width:${pct}%"></div></div>
      <div class="muted">${num(progress.files)} file trovati · ${human(progress.bytes)}${used ? ` di circa ${human(used)}` : ""}</div>
      <div class="toolbar" style="margin-top:16px"><button class="btn" id="back">← Tutti i dischi</button><button class="btn" id="stop">Annulla analisi</button></div>
      ${d && d.file_system === "NTFS" && !isAdminCached ? `<div class="muted" style="margin-top:10px">⚡ Aprendo SpazioLibero come amministratore, i dischi NTFS si analizzano in pochi secondi leggendo il loro indice.</div>` : ""}
    </div>`;
  app.querySelector<HTMLButtonElement>("#stop")!.onclick = () => invoke("cancel_scan");
  app.querySelector<HTMLButtonElement>("#back")!.onclick = showHome;
}

listen<{ root: string; files: number; bytes: number }>("scan-progress", (e) => {
  if (!scanning || norm(e.payload.root) !== norm(scanning)) return;
  progress = e.payload;
  if (current !== "dischi" || view.kind !== "scan") return;
  // aggiorna solo i numeri, senza ridisegnare (la barra scorre fluida)
  const d = drives.find((x) => norm(x.path) === norm(scanning!));
  const used = d ? d.total - d.free : 0;
  const pct = used ? Math.min(99, (progress.bytes / used) * 100) : 0;
  const big = app.querySelector<HTMLElement>(".bignum"), bar = app.querySelector<HTMLElement>(".loader > div"), m = app.querySelector<HTMLElement>(".scanbox .muted");
  if (big) big.textContent = used ? pct.toFixed(0) + "%" : human(progress.bytes);
  if (bar) bar.style.width = pct + "%";
  if (m) m.textContent = `${num(progress.files)} file trovati · ${human(progress.bytes)}${used ? ` di circa ${human(used)}` : ""}`;
});
listen<{ root: string; size: number; files: number; seconds: number; cancelled: boolean; fast?: boolean }>("scan-done", async (e) => {
  await refreshScans();
  if (e.payload.cancelled) { toast("Analisi annullata"); if (current === "dischi" && view.kind === "scan") showHome(); return; }
  toast(`${e.payload.fast ? "⚡ Analisi lampo" : "✓ Analisi"} di ${e.payload.root} completata: ${num(e.payload.files)} file, ${human(e.payload.size)} in ${e.payload.seconds.toFixed(1)} s`);
  lastDir.delete(norm(e.payload.root));
  if (current === "dischi" && view.kind === "scan") { history.length = 0; showDir(e.payload.root, false); }
  else if (current === "dischi" && view.kind === "home") showHome();
  else if (current === "panoramica") showOverview();


});

function crumbs(root: string, dir: string): string {
  const rest = dir.slice(root.length).split(/[\\/]/).filter(Boolean);
  let acc = root;
  const parts = [`<span class="crumb ${rest.length ? "" : "last"}" data-dir="${esc(root)}">💽 ${esc(root)}</span>`];
  rest.forEach((r, i) => {
    acc = acc.replace(/[\\/]$/, "") + "\\" + r;
    parts.push(`<span class="sep">›</span><span class="crumb ${i === rest.length - 1 ? "last" : ""}" data-dir="${esc(acc)}">${esc(r)}</span>`);
  });
  return parts.join("");
}

async function showDir(dir: string, push = true) {
  const root = rootOf(dir);
  if (!root) return showHome();

  let items: Item[];
  try { items = await invoke<Item[]>("list_dir", { path: dir }); }
  catch (e) { toast(String(e)); return; }
  if (push && view.kind === "dir" && view.dir !== dir) history.push(view.dir);
  view = { kind: "dir", dir };
  lastDir.set(norm(root), dir);

  const total = items.reduce((a, i) => a + i.on_disk, 0);
  const filesTotal = items.reduce((a, i) => a + i.size, 0);
  const cloudTotal = items.reduce((a, i) => a + i.cloud_bytes, 0);
  // Per tipo di file in tutta la cartella (sottocartelle comprese)
  const cats = await invoke<[string, number][]>("dir_categories", { path: dir }).catch(() => [] as [string, number][]);
  type Growth = { since: number; total: number | null; items: Record<string, number>; top: [string, number][] };
  const gr = await invoke<Growth>("dir_growth", { path: dir }).catch(() => ({ since: 0, total: null, items: {}, top: [] } as Growth));
  const since = gr.since ? sinceText(gr.since) : "";
  const top = gr.top.filter(([, d]) => d > 0).slice(0, 6);

  app.innerHTML = `<div class="navbar">
      <button class="btn" id="back" ${history.length ? "" : "disabled"}>← Indietro</button>
      <button class="btn" id="up" ${norm(dir) === norm(root) ? "disabled" : ""}>↑ Su</button>
      <button class="btn" id="home">💽 Tutti i dischi</button>
      <span style="width:6px"></span>${crumbs(root, dir)}
      <span style="flex:1"></span><input type="search" id="find" placeholder="🔎 Cerca qui dentro…" size="22">
    </div>
    <div class="presets">${SEARCH_PRESETS.map((p, i) => `<button class="chip" data-preset="${i}">${p.title}</button>`).join("")}</div>
    <div class="summary"><span class="bignum">${human(total)}</span><span class="muted" title="Occupa sul disco: lo spazio che si libera davvero. Dimensione dei file: quanto pesano i file, come li vede Esplora file.">occupa sul disco${Math.abs(filesTotal - total) > 1e6 ? ` · ${human(filesTotal)} di file` : ""} · ${num(items.length)} elementi · dal più pesante${cloudTotal ? ` · ☁️ ${human(cloudTotal)} solo su OneDrive` : ""}</span>
      ${gr.total !== null && Math.abs(gr.total) >= 100e6 ? `<span class="growth ${gr.total > 0 ? "up" : "down"}" title="Rispetto all'analisi del ${date(gr.since)}">${gr.total > 0 ? "▲ +" : "▼ −"}${human(Math.abs(gr.total))} ${since}</span>` : ""}
      <span style="flex:1"></span><span id="trashbox"></span></div>
    ${top.length && norm(dir) === norm(root) ? `<details class="grewbox" open><summary>📈 Cosa è cresciuto ${since}</summary>
      <div class="grewlist">${top.map(([p, d]) => `<a href="#" data-go="${esc(p)}"><span>${esc(p.slice(root.replace(/[\\/]$/, "").length + 1) || p)}</span><b>+${human(d)}</b></a>`).join("")}</div></details>` : ""}
    <div class="catbar">${cats.map(([c, v]) => `<div title="${cat(c).label}: ${human(v)}" style="width:${(v / Math.max(total, 1)) * 100}%;background:${cat(c).color}"></div>`).join("")}</div>
    <div class="muted" style="margin:-2px 0 6px">Di cosa è fatto questo spazio:</div>
    <div class="legend">${cats.slice(0, 7).map(([c, v]) => `<span><i style="background:${cat(c).color}"></i>${cat(c).label} ${human(v)}</span>`).join("")}</div>
    <div class="grid">${items.slice(0, 400).map((i, n) => {
      const c = cat(i.category);
      const allCloud = i.cloud_bytes > 0 && i.cloud_bytes >= i.size;
      return `<div class="tile ${i.is_dir ? "dir" : ""} ${selected.has(i.path) ? "sel" : ""}" data-path="${esc(i.path)}" data-dir="${i.is_dir}" title="${esc(i.path)}" style="animation-delay:${Math.min(n, 30) * 12}ms">
        <input type="checkbox" ${selected.has(i.path) ? "checked" : ""} title="Seleziona per spostare nel Cestino">
        <div class="ic" style="background:${c.color}22;box-shadow:inset 0 0 0 1px ${c.color}44">${i.unreadable ? "🔒" : c.ic}${i.cloud_bytes ? `<span class="cloud" title="${allCloud ? "Solo su OneDrive: non occupa spazio su questo disco" : `${human(i.cloud_bytes)} sono solo su OneDrive`}">☁️</span>` : ""}</div>
        <div class="nm">${esc(i.name)}</div>
        <div class="sz">${human(i.on_disk)}</div>
        ${growthNote(gr.items[i.path], since)}
        ${sizeNote(i, allCloud)}
        <div class="pc">${(i.share * 100).toFixed(1)}%${i.is_dir ? ` · ${num(i.files)} file` : ` · ${date(i.modified)}`}</div>
        <div class="share"><div style="width:${Math.max(i.share * 100, 1)}%;background:${c.color}"></div></div>
      </div>`;
    }).join("")}</div>
    ${items.length > 400 ? `<p class="muted">Mostrati i 400 elementi più grandi su ${num(items.length)}.</p>` : ""}
    ${items.length === 0 ? `<p class="muted">Cartella vuota.</p>` : ""}`;

  app.querySelector<HTMLButtonElement>("#back")!.onclick = () => { const p = history.pop(); if (p) showDir(p, false); };
  app.querySelector<HTMLButtonElement>("#up")!.onclick = () => {
    const parent = dir.replace(/[\\/]+$/, "").replace(/[\\/][^\\/]*$/, "");
    showDir(norm(parent).length < norm(root).length ? root : parent);
  };
  app.querySelector<HTMLButtonElement>("#home")!.onclick = showHome;
  app.querySelectorAll<HTMLElement>(".crumb").forEach((a) => (a.onclick = () => showDir(a.dataset.dir!)));
  app.querySelectorAll<HTMLElement>("[data-go]").forEach((a) => (a.onclick = (e) => { e.preventDefault(); showDir(a.dataset.go!); }));
  app.querySelectorAll<HTMLButtonElement>("[data-preset]").forEach((b) => (b.onclick = () => { const p = SEARCH_PRESETS[Number(b.dataset.preset)]; showSearch(dir, p.query, p.title); }));
  const find = app.querySelector<HTMLInputElement>("#find")!;
  find.onkeydown = (e) => { if (e.key === "Enter" && find.value.trim()) showSearch(dir, { text: find.value.trim(), folders: true }, `Risultati per «${find.value.trim()}»`); };
  app.querySelectorAll<HTMLElement>(".tile").forEach((t) => {
    const cb = t.querySelector("input")!;
    cb.onclick = (ev) => { ev.stopPropagation(); toggle(t.dataset.path!, cb.checked); t.classList.toggle("sel", cb.checked); };
    if (t.dataset.dir === "true") t.onclick = () => showDir(t.dataset.path!);
  });
  renderTrashBox(() => showDir(dir, false));
}

// ---------- Cerca e "i 100 file più grandi" ----------
const SEARCH_PRESETS: { title: string; query: SearchQuery }[] = [
  { title: "🏆 I 100 file più grandi", query: { limit: 100 } },
  { title: "🎬 Video oltre 1 GB", query: { category: "video", min_size: 1e9 } },
  { title: "🕸️ Non modificati da un anno (oltre 100 MB)", query: { older_days: 365, min_size: 100e6 } },
  { title: "📥 Nei Download", query: { downloads: true, min_size: 1e6 } },
];
type Hit = { path: string; name: string; on_disk: number; size: number; cloud_bytes: number; modified: number; is_dir: boolean; category: string };
let searchSort: "size" | "date" = "size";
async function showSearch(dir: string, query: SearchQuery, title: string) {
  const root = rootOf(dir);
  if (!root) return showHome();
  let hits: Hit[];
  try { hits = await invoke<Hit[]>("search_files", { path: dir, query }); } catch (e) { toast(String(e)); return; }
  hits = hits.filter((h) => !trashed.has(h.path));
  if (searchSort === "date") hits = [...hits].sort((a, b) => (a.modified || 9e12) - (b.modified || 9e12));
  view = { kind: "search", dir, query, title };
  const parent = (p: string) => p.replace(/[\\/][^\\/]*$/, "");
  const total = hits.reduce((a, h) => a + h.on_disk, 0);
  app.innerHTML = `<div class="navbar">
      <button class="btn" id="back">← Torna alla cartella</button>
      <span style="width:6px"></span>${crumbs(root, dir)}
      <span style="flex:1"></span><input type="search" id="find" placeholder="🔎 Cerca qui dentro…" size="22" value="${esc(query.text ?? "")}">
    </div>
    <div class="presets">${SEARCH_PRESETS.map((p, i) => `<button class="chip ${p.title === title ? "on" : ""}" data-preset="${i}">${p.title}</button>`).join("")}</div>
    <div class="summary"><span class="bignum">${human(total)}</span><span class="muted">${esc(title)} · ${num(hits.length)} ${hits.length === 1 ? "risultato" : "risultati"}${hits.length >= (query.limit || 500) ? " (i più pesanti)" : ""}</span>
      <select id="ssort"><option value="size">Ordina: più pesanti</option><option value="date">Ordina: più vecchi</option></select>
      <span style="flex:1"></span><span id="trashbox"></span></div>
    ${hits.length ? "" : `<p class="muted">Nessun risultato.</p>`}
    <div class="list">${hits.map((h) => `<label class="row">
      <input type="checkbox" data-path="${esc(h.path)}" ${selected.has(h.path) ? "checked" : ""}>
      <span style="font-size:20px">${cat(h.category).ic}</span>
      <div class="main"><div class="t">${esc(h.name)}${h.cloud_bytes ? ` <span class="muted">☁️ solo online</span>` : ""}</div>
        <div class="muted"><a href="#" class="inlink" data-dir="${esc(h.is_dir ? h.path : parent(h.path))}">${esc(h.is_dir ? h.path : parent(h.path))}</a> · modificato il ${date(h.modified)}</div></div>
      <div class="num">${human(h.on_disk)}</div></label>`).join("")}</div>`;
  const ss = app.querySelector<HTMLSelectElement>("#ssort")!;
  ss.value = searchSort;
  ss.onchange = () => { searchSort = ss.value as "size" | "date"; showSearch(dir, query, title); };
  app.querySelector<HTMLButtonElement>("#back")!.onclick = () => showDir(dir, false);
  app.querySelectorAll<HTMLElement>(".crumb").forEach((a) => (a.onclick = () => showDir(a.dataset.dir!)));
  app.querySelectorAll<HTMLButtonElement>("[data-preset]").forEach((b) => (b.onclick = () => { const p = SEARCH_PRESETS[Number(b.dataset.preset)]; showSearch(dir, p.query, p.title); }));
  app.querySelectorAll<HTMLElement>(".inlink").forEach((a) => (a.onclick = (e) => { e.preventDefault(); showDir(a.dataset.dir!); }));
  const find = app.querySelector<HTMLInputElement>("#find")!;
  find.onkeydown = (e) => { if (e.key === "Enter") find.value.trim() ? showSearch(dir, { text: find.value.trim(), folders: true }, `Risultati per «${find.value.trim()}»`) : showDir(dir, false); };
  app.querySelectorAll<HTMLInputElement>("input[data-path]").forEach((cb) => {
    cb.onchange = () => { cb.checked ? selected.add(cb.dataset.path!) : selected.delete(cb.dataset.path!); if (cb.checked) botAdvise(cb.dataset.path!); renderTrashBox(() => showSearch(dir, query, title)); };
  });
  renderTrashBox(() => showSearch(dir, query, title));
}

/** "da lunedì", "da ieri", "dal 3/12". */
function sinceText(t: number): string {
  const d = new Date(t * 1000), days = Math.floor((Date.now() / 1000 - t) / 86400);
  if (days < 1) return "da oggi";
  if (days < 2) return "da ieri";
  if (days < 7) return "da " + d.toLocaleDateString("it-IT", { weekday: "long" });
  return "dal " + d.toLocaleDateString("it-IT", { day: "numeric", month: "numeric" });
}
function growthNote(delta: number | undefined, since: string): string {
  if (delta === undefined || Math.abs(delta) < 100e6) return "";
  return `<div class="pc growth ${delta > 0 ? "up" : "down"}">${delta > 0 ? "▲ +" : "▼ −"}${human(Math.abs(delta))} ${since}</div>`;
}

/** Seconda riga della tessera: quando lo spazio sul disco è diverso dalla dimensione dei file. */
function sizeNote(i: Item, allCloud: boolean): string {
  if (allCloud) return `<div class="pc cloudtxt" title="${human(i.size)} di file, tutti solo su OneDrive">solo su OneDrive · ${human(i.size)}</div>`;
  const diff = Math.abs(i.size - i.on_disk);
  const differs = diff > 1e6 && diff > i.size * 0.05;
  if (!differs && !i.cloud_bytes) return "";
  const why = i.cloud_bytes ? `${human(i.cloud_bytes)} solo su OneDrive` : i.on_disk < i.size ? "compressi o con più nomi" : "spazio a blocchi interi";
  return `<div class="pc ${i.cloud_bytes ? "cloudtxt" : ""}" title="Dimensione dei file: ${human(i.size)}. Sul disco: ${human(i.on_disk)} (${why}).">${i.cloud_bytes ? `${human(i.cloud_bytes)} solo online` : `${human(i.size)} di file`}</div>`;
}

function toggle(path: string, on: boolean) {
  on ? selected.add(path) : selected.delete(path);
  if (on) botAdvise(path);
  renderTrashBox(() => { if (view.kind === "dir") showDir(view.dir, false); });
}

/** Azioni sugli elementi selezionati: Cestino (con conferma) o spostamento su un altro disco. */
function renderTrashBox(after: () => void) {
  const box = document.querySelector<HTMLElement>("#trashbox");
  if (!box) return;
  if (selected.size === 0) { box.innerHTML = ""; return; }
  const n = selected.size;
  const inOd = odRoots.length > 0 && [...selected].every((p) => odRoots.some((r) => norm(p) === norm(r) || norm(p).startsWith(norm(r) + "\\")));
  box.innerHTML = `<div class="actions-wrap">
      ${inOd ? `<button class="btn" id="odfree" title="Restano visibili e su OneDrive, ma non occupano spazio sul PC. Si riscaricano quando li apri (serve internet).">☁️ Lascia solo online (${n})</button>` : ""}
      ${n === 1 && !inOd ? `<button class="btn" id="compress" title="Compressione di Windows: i file restano usabili come prima e occupano meno.">🗜️ Comprimi</button>` : ""}
      <button class="btn" id="move">➡️ Sposta su un altro disco (${n})</button>
      <button class="btn danger" id="trash">🗑️ Sposta nel Cestino (${n})</button>
    </div>`;
  box.querySelector<HTMLButtonElement>("#trash")!.onclick = () => {
    box.innerHTML = `Spostare ${n} ${n === 1 ? "elemento" : "elementi"} nel Cestino? <button class="btn danger" id="yes">Sì</button> <button class="btn" id="no">No</button>`;
    box.querySelector<HTMLButtonElement>("#no")!.onclick = () => renderTrashBox(after);
    box.querySelector<HTMLButtonElement>("#yes")!.onclick = async () => {
      const out = await invoke<DeleteOutcome[]>("move_to_trash", { paths: [...selected] });
      selected.clear();
      out.filter((o) => o.ok).forEach((o) => trashed.add(o.path));
      const ok = out.filter((o) => o.ok).length;
      const bad = out.filter((o) => !o.ok);
      toast(`${ok} spostati nel Cestino.` + (bad.length ? ` ${bad.length} non spostati: ${bad[0].message}` : ""));
      await refreshScans();
      after();
    };
  };
  box.querySelector<HTMLButtonElement>("#move")!.onclick = () => openMovePanel(box, after);
  box.querySelector<HTMLButtonElement>("#compress")?.addEventListener("click", () => {
    const p = [...selected][0];
    compressDialog(p, p.split(/[\\/]/).filter(Boolean).pop() ?? p, () => { selected.clear(); after(); });
  });
  box.querySelector<HTMLButtonElement>("#odfree")?.addEventListener("click", async () => {
    const out = await invoke<DeleteOutcome[]>("onedrive_free", { paths: [...selected] });
    const ok = out.filter((o) => o.ok).length, bad = out.filter((o) => !o.ok);
    selected.clear();
    toast(`☁️ ${ok} lasciati solo online: OneDrive libera lo spazio entro pochi minuti. Rianalizza il disco per vedere i numeri nuovi.` + (bad.length ? ` ${bad.length} non riusciti: ${bad[0].message}` : ""));
    after();
  });
}

/** Pannello sotto i pulsanti: scegli il disco (o una cartella) dove spostare. */
async function openMovePanel(box: HTMLElement, after: () => void) {
  box.querySelector(".movepanel")?.remove();
  const [ds] = await Promise.all([invoke<Drive[]>("list_drives"), loadHealth()]);
  const first = [...selected][0] ?? "";
  const here = ds.find((d) => norm(first).startsWith(norm(d.path)));
  const others = ds.filter((d) => d !== here && d.kind !== "cdrom");
  const panel = document.createElement("div");
  panel.className = "movepanel";
  panel.innerHTML = `<div class="muted" style="margin-bottom:8px">Dove li sposto?</div>
    ${others.map((d) => `<button class="mv-drive" data-path="${esc(d.path)}">
        <span style="font-size:22px">${d.kind === "removable" ? "🔌" : d.kind === "network" ? "🌐" : "💽"}</span>
        <span class="mv-main"><b>${esc(d.label || "Disco")} (${esc(d.path.replace(/\\$/, ""))})</b><span class="muted">${human(d.free)} liberi</span>${healthWarning(d.path) ? `<span class="hwarn">⚠️ ${esc(healthWarning(d.path))}</span>` : ""}</span></button>`).join("")
      || `<div class="muted">Nessun altro disco collegato.</div>`}
    <button class="mv-drive" id="pick"><span style="font-size:22px">📂</span><span class="mv-main"><b>Scegli una cartella…</b><span class="muted">anche sullo stesso disco</span></span></button>
    <div class="muted" style="margin-top:8px">Sui dischi li metto nella cartella «Spostati da SpazioLibero».</div>`;
  box.appendChild(panel);
  const close = (e: MouseEvent) => { if (!box.contains(e.target as Node)) { panel.remove(); document.removeEventListener("mousedown", close); } };
  setTimeout(() => document.addEventListener("mousedown", close));
  panel.querySelectorAll<HTMLButtonElement>(".mv-drive[data-path]").forEach((b) => {
    b.onclick = () => {
      const go = () => doMove(b.dataset.path!.replace(/[\\/]?$/, "\\") + "Spostati da SpazioLibero", after);
      if (!healthWarning(b.dataset.path!) || b.dataset.sure) return go();
      // Disco con problemi: chiede una seconda conferma prima di spostarci sopra i file.
      b.dataset.sure = "1";
      b.querySelector(".mv-main")!.insertAdjacentHTML("beforeend", `<span class="hwarn"><b>Clicca di nuovo per spostare lo stesso.</b></span>`);
    };
  });
  panel.querySelector<HTMLButtonElement>("#pick")!.onclick = async () => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const dir = await open({ directory: true, title: "Dove sposto i file?" });
    if (typeof dir === "string") doMove(dir, after);
  };
}

type MoveOutcome = { from: string; to: string; ok: boolean; message: string; bytes: number };
async function doMove(dest: string, after: () => void) {
  const paths = [...selected];
  const overlay = document.createElement("div");
  overlay.className = "overlay";
  overlay.innerHTML = `<div class="scanbox" style="min-width:420px"><div class="bignum" id="mvpct">0%</div>
    <div class="loader"><div id="mvbar" style="width:0%"></div></div><div class="muted" id="mvtxt">Sposto ${paths.length} elementi in ${esc(dest)}…</div></div>`;
  document.body.appendChild(overlay);
  const un = await listen<{ done: number; total: number; current: string }>("move-progress", (e) => {
    const p = e.payload.total ? (e.payload.done / e.payload.total) * 100 : 0;
    overlay.querySelector("#mvpct")!.textContent = `${p.toFixed(0)}%`;
    (overlay.querySelector("#mvbar") as HTMLElement).style.width = `${p}%`;
    overlay.querySelector("#mvtxt")!.textContent = `${e.payload.current} · ${human(e.payload.done)} di ${human(e.payload.total)}`;
  });
  try {
    const out = await invoke<MoveOutcome[]>("move_items", { paths, dest });
    const ok = out.filter((o) => o.ok), bad = out.filter((o) => !o.ok);
    ok.forEach((o) => { selected.delete(o.from); trashed.add(o.from); });
    toast(`✓ ${ok.length} spostati (${human(ok.reduce((a, o) => a + o.bytes, 0))}).` + (bad.length ? ` ${bad.length} non spostati: ${bad[0].message}` : ""));
  } catch (e) { toast(String(e)); }
  un();
  overlay.remove();
  await refreshScans();
  after();
}

// ---------- Cartelle doppie tra dischi (idea 17) ----------
type DirCopy = { path: string; drive: string; modified: number };
type FolderDup = { name: string; size: number; files: number; copies: DirCopy[]; verified: boolean; remove: number; fixed: string[] };
const backupKey = (g: FolderDup) => `${g.name}|${g.size}`;
async function renderDirDupes() {
  const box = app.querySelector<HTMLElement>("#dirdupes");
  if (!box) return;
  const scannedDrives = new Set(scans.map((s) => s.root.slice(0, 2).toUpperCase()));
  const head = `<h3>👯 Cartelle doppie tra dischi</h3>`;
  if (scannedDrives.size < 2) {
    box.innerHTML = `${head}<div class="muted">Analizza almeno due dischi (per esempio C: e D:) e ti dico quali cartelle intere hai copiato due volte, magari con un «backup a mano».</div>`;
    return;
  }
  box.innerHTML = `${head}<div class="muted">Confronto le analisi e controllo un campione dei file…</div><div class="loader indet"><div></div></div>`;
  const all = await invoke<FolderDup[]>("folder_dupes").catch(() => [] as FolderDup[]);
  if (!app.querySelector("#dirdupes")) return;
  const kept: string[] = JSON.parse(localStorage.getItem("backupVoluti") ?? "[]");
  const list = all.filter((g) => !kept.includes(backupKey(g)));
  if (!list.length) {
    box.innerHTML = `${head}<div class="muted">✓ Nessuna cartella grande copiata due volte tra i dischi analizzati${kept.length ? ` (${kept.length} segnate come backup voluti)` : ""}.</div>`;
    return;
  }
  const fill = (d: string) => { const x = drives.find((y) => norm(y.path) === norm(d)); return x && x.total ? Math.round(((x.total - x.free) / x.total) * 100) : 0; };
  const L = (d: string) => esc(d.replace(/\\$/, ""));
  box.innerHTML = `${head}<div class="sub">Cartelle uguali (stessi file, stesse dimensioni, contenuto controllato a campione). Ti propongo di togliere la copia dal disco più pieno: va nel Cestino. <b>Se è un backup voluto, tienila.</b></div>
    <div class="list">${list.map((g, i) => {
      const rm = g.copies[g.remove], keep = g.copies.find((_, j) => j !== g.remove)!;
      const canTrash = g.fixed.some((f) => norm(f) === norm(rm.drive));
      return `<div class="row" data-i="${i}"><span style="font-size:22px">👯</span>
        <div class="main"><div class="t">${esc(g.name)} <span class="muted">· ${num(g.files)} file</span></div>
          ${g.copies.map((c, j) => `<div class="muted" style="overflow-wrap:anywhere">${j === g.remove ? "➖" : "✅"} ${esc(c.path)} <span class="dbadge">${L(c.drive)} pieno al ${fill(c.drive)}%</span></div>`).join("")}
          <div class="muted" style="margin-top:4px">${canTrash ? `Tolgo quella su ${L(rm.drive)} e tengo quella su ${L(keep.drive)}.` : `La copia da togliere è su ${L(rm.drive)}, che non ha il Cestino: se vuoi, eliminala a mano.`}</div></div>
        <div class="num">${human(g.size)}</div>
        <div class="btns">${canTrash ? `<button class="btn" data-rm="${i}">Togli da ${L(rm.drive)}</button>` : ""}<button class="btn" data-keep="${i}">È un backup</button></div></div>`;
    }).join("")}</div>`;
  box.querySelectorAll<HTMLButtonElement>("[data-keep]").forEach((b) => (b.onclick = () => {
    kept.push(backupKey(list[Number(b.dataset.keep)]));
    localStorage.setItem("backupVoluti", JSON.stringify(kept));
    toast("✓ La lascio stare: non te la riproporrò.");
    renderDirDupes();
  }));
  box.querySelectorAll<HTMLButtonElement>("[data-rm]").forEach((b) => (b.onclick = () => {
    const g = list[Number(b.dataset.rm)];
    const rm = g.copies[g.remove], keep = g.copies.find((_, j) => j !== g.remove)!;
    const cell = b.parentElement!;
    cell.innerHTML = `<span>È il tuo backup? <button class="btn danger">No, togli</button> <button class="btn">Sì, lasciala</button></span>`;
    const [yes, no] = cell.querySelectorAll("button");
    no.onclick = () => { kept.push(backupKey(g)); localStorage.setItem("backupVoluti", JSON.stringify(kept)); renderDirDupes(); };
    yes.onclick = async () => {
      yes.disabled = true;
      try {
        const out = await invoke<DeleteOutcome[]>("trash_dup_copy", { remove: rm.path, keep: keep.path });
        if (out.every((o) => o.ok)) toast(`✓ «${g.name}» tolta da ${rm.drive.replace(/\\$/, "")}: è nel Cestino. Resta la copia su ${keep.drive.replace(/\\$/, "")}.`);
        else toast(out.find((o) => !o.ok)?.message ?? "Non riuscito");
      } catch (e) { toast(String(e)); }
      await refreshScans();
      renderDirDupes();
    };
  }));
}

// ---------- Cartelle personali su un altro disco ----------
type KFolder = { id: string; label: string; path: string; size: number; drive: string; blocked: string };
type KMoved = { from: string; to: string; bytes: number; left: number };
const KF_ICON: Record<string, string> = { documents: "📄", downloads: "⬇️", pictures: "🖼️", videos: "🎬", music: "🎵", desktop: "🖥️" };
async function renderKnownFolders() {
  const box = app.querySelector<HTMLElement>("#kfolders");
  if (!box) return;
  const [{ folders, targets }] = await Promise.all([invoke<{ folders: KFolder[]; targets: Drive[] }>("known_folders"), loadHealth()]);
  if (!app.querySelector("#kfolders") || !folders.length) return;
  const rows = folders.map((f) => {
    const dests = targets.filter((d) => norm(d.path) !== norm(f.drive));
    const btns = f.blocked ? `<span class="muted" title="${esc(f.blocked)}">☁️ OneDrive</span>`
      : dests.length ? dests.map((d) => `<button class="btn" data-kf="${f.id}" data-dest="${esc(d.path)}">Sposta su ${esc(d.path.replace(/\\$/, ""))}</button>`).join("")
      : "";
    return `<div class="row"><span style="font-size:22px">${KF_ICON[f.id] ?? "📁"}</span><div class="main"><div class="t">${esc(f.label)}</div>
      <div class="muted" style="overflow-wrap:anywhere">${esc(f.path)}${f.blocked ? " · " + esc(f.blocked) : ""}</div></div><div class="num">${human(f.size)}</div>${btns}</div>`;
  }).join("");
  box.innerHTML = `<h3>📁 Le tue cartelle personali</h3>
    <div class="sub">Se il disco di sistema è pieno puoi spostare Documenti, Download, Immagini… su un altro disco interno. Copio tutto, controllo, dico a Windows il nuovo posto (come la scheda «Percorso») e solo alla fine tolgo l'originale. I programmi continuano a trovarle.</div>
    <div class="list">${rows}</div>
    ${targets.length > 1 ? "" : `<div class="muted" style="margin-top:8px">Serve un secondo disco interno per spostarle.</div>`}
    <div class="toolbar" style="margin-top:10px"><button class="btn" id="saveloc">⚙️ Dove vengono salvati i nuovi contenuti</button>
    <span class="muted">Impostazione di Windows per app, musica, foto e mappe nuove.</span></div>`;
  box.querySelector<HTMLButtonElement>("#saveloc")!.onclick = () => invoke("open_save_locations").catch((e) => toast(String(e)));
  box.querySelectorAll<HTMLButtonElement>("[data-kf]").forEach((b) => {
    const f = folders.find((x) => x.id === b.dataset.kf)!;
    b.onclick = () => confirmKnownMove(f, b.dataset.dest!);
  });
}

function confirmKnownMove(f: KFolder, dest: string) {
  const d = dest.replace(/\\$/, "");
  const overlay = document.createElement("div");
  overlay.className = "overlay";
  overlay.innerHTML = `<div class="scanbox" style="max-width:520px;text-align:left">
    <h3 style="margin-top:0">Sposto «${esc(f.label)}» su ${esc(d)}?</h3>
    <div class="muted">Da <b>${esc(f.path)}</b> a <b>${esc(d)}\\${esc(f.label)}</b> · ${human(f.size)}</div>
    <ul class="muted" style="margin:12px 0 0 18px;padding:0;line-height:1.6">
      <li>Chiudi i programmi che usano file di questa cartella.</li>
      <li>Se la copia non riesce, l'originale resta com'era.</li>
      <li>Libera circa ${human(f.size)} su ${esc(f.drive.replace(/\\$/, ""))}.</li>
      ${healthWarning(dest) ? `<li class="hwarn">⚠️ ${esc(healthWarning(dest))}</li>` : ""}</ul>
    <div class="actions" style="margin-top:16px;justify-content:flex-end"><button class="btn" id="no">Annulla</button><button class="btn primary" id="yes">Sposta</button></div></div>`;
  document.body.appendChild(overlay);
  overlay.querySelector<HTMLButtonElement>("#no")!.onclick = () => overlay.remove();
  overlay.querySelector<HTMLButtonElement>("#yes")!.onclick = async () => {
    overlay.innerHTML = `<div class="scanbox" style="min-width:420px"><div class="bignum" id="mvpct">0%</div>
      <div class="loader"><div id="mvbar" style="width:0%"></div></div><div class="muted" id="mvtxt">Copio ${esc(f.label)} su ${esc(d)}…</div></div>`;
    const un = await listen<{ done: number; total: number }>("move-progress", (e) => {
      const p = e.payload.total ? Math.min(100, (e.payload.done / e.payload.total) * 100) : 0;
      overlay.querySelector("#mvpct")!.textContent = `${p.toFixed(0)}%`;
      (overlay.querySelector("#mvbar") as HTMLElement).style.width = `${p}%`;
      overlay.querySelector("#mvtxt")!.textContent = `${human(e.payload.done)} di ${human(e.payload.total)}`;
    });
    try {
      const m = await invoke<KMoved>("move_known_folder", { id: f.id, dest });
      toast(`✓ ${f.label} ora è in ${m.to} (${human(m.bytes)} liberati).` + (m.left ? ` ${m.left} elementi in uso sono rimasti in ${m.from}: puoi toglierli dopo un riavvio.` : ""));
    } catch (e) { toast(String(e)); }
    un();
    overlay.remove();
    drives = await invoke<Drive[]>("list_drives");
    if (view.kind === "home") showHome();
  };
}

// ---------- Spazio nascosto di Windows ----------
type Hidden = { is_admin: boolean; recycle_bytes: number; recycle_items: number; hibernate_bytes: number; restore_bytes: number | null; restore_points: number | null;
  ram_bytes: number; hibernate_reduced: boolean; restore_limit: number | null; system_total: number; reserved_on: boolean | null };
const RESTORE_PCT = 5;
const UNLIMITED = 2 ** 63;
/** Limite dei punti di ripristino in parole: "senza limite" o "25 GB (5% del disco)". */
function limitText(limit: number, total: number): string {
  if (limit >= UNLIMITED || (total && limit >= total)) return "senza limite";
  return `${human(limit)}${total ? ` (${Math.round((limit / total) * 100)}% del disco)` : ""}`;
}
const limitAbove = (h: Hidden) => h.restore_limit !== null && h.system_total > 0 && h.restore_limit > (h.system_total / 100) * (RESTORE_PCT + 1);
const reduceSaving = (h: Hidden) => Math.max(0, h.hibernate_bytes - h.ram_bytes / 5);
const limitSaving = (h: Hidden) => Math.max(0, (h.restore_bytes ?? 0) - (h.system_total / 100) * RESTORE_PCT);

async function renderHidden() {
  const box = app.querySelector<HTMLElement>("#hidden");
  if (!box) return;
  const h = await invoke<Hidden>("hidden_space");
  if (!app.querySelector("#hidden")) return;
  const adminNote = h.is_admin ? "" : ` <a href="#" class="adm">Apri come amministratore</a> per usarlo.`;
  const row = (ic: string, title: string, desc: string, size: string, btn: string) =>
    `<div class="row"><span style="font-size:22px">${ic}</span><div class="main"><div class="t">${title}</div><div class="muted">${desc}</div></div><div class="num">${size}</div><div class="btns">${btn}</div></div>`;
  // Ibernazione: prima la scelta gentile (riduci), poi quella drastica (spegni).
  const canReduce = h.hibernate_bytes > 0 && !h.hibernate_reduced && h.ram_bytes > 0 && reduceSaving(h) > 0;
  const hiberDesc = !h.hibernate_bytes ? "Ibernazione già spenta."
    : h.hibernate_reduced ? "Già ridotto: l'avvio rapido funziona, «Iberna» non c'è. Spegnendolo del tutto il PC si accende qualche secondo più lentamente." + adminNote
    : `Serve per «Iberna» e per l'avvio rapido. <b>Riduci</b> libera circa ${human(reduceSaving(h))} e l'avvio rapido continua a funzionare (sparisce solo «Iberna»). <b>Spegni</b> toglie tutto, ma il PC si accende più lentamente.` + adminNote;
  const hiberBtns = h.hibernate_bytes && h.is_admin ? (canReduce ? `<button class="btn primary" data-act="hreduce">Riduci</button>` : "") + `<button class="btn" data-act="hiber">Spegni</button>` : "";
  // Punti di ripristino: limitare (Windows tiene i recenti) prima di eliminare.
  const canLimit = h.is_admin && limitAbove(h);
  const restoreDesc = h.restore_bytes === null ? "Copie di sicurezza di Windows." + adminNote
    : `${num(h.restore_points ?? 0)} punti · limite: ${h.restore_limit === null ? "?" : limitText(h.restore_limit, h.system_total)}. `
      + (canLimit ? `<b>Limita al ${RESTORE_PCT}%</b> tiene i punti recenti e Windows cancella da solo i più vecchi${limitSaving(h) ? ` (libera circa ${human(limitSaving(h))})` : ""}. ` : "")
      + ((h.restore_points ?? 0) > 1 ? "<b>Elimina vecchi</b> tiene solo il più recente." : "");
  const restoreBtns = (canLimit ? `<button class="btn primary" data-act="rlimit">Limita al ${RESTORE_PCT}%</button>` : "")
    + (h.is_admin && (h.restore_points ?? 0) > 1 ? `<button class="btn" data-act="restore">Elimina vecchi</button>` : "");
  box.innerHTML = `<h3>🕵️ Spazio nascosto di Windows</h3><div class="list">
    ${row("🗑️", "Cestino", `${num(h.recycle_items)} elementi. Svuotandolo li elimini per sempre.`, human(h.recycle_bytes),
      h.recycle_items ? `<button class="btn" data-act="recycle">Svuota</button>` : `<span class="muted">vuoto</span>`)}
    ${row("🌙", "File di ibernazione", hiberDesc, human(h.hibernate_bytes), hiberBtns)}
    ${row("⏪", "Punti di ripristino", restoreDesc, h.restore_bytes === null ? "?" : human(h.restore_bytes), restoreBtns)}
    ${h.reserved_on === null ? "" : row("📦", "Spazio riservato agli aggiornamenti", h.reserved_on
      ? "Windows tiene da parte circa 7 GB per installare gli aggiornamenti. Ti consiglio di lasciarlo acceso: senza, gli aggiornamenti possono fallire quando il disco è pieno."
      : "Spento: gli aggiornamenti usano lo spazio libero del disco. Se falliscono, liberane un po' prima di riprovare.", h.reserved_on ? "≈ 7 GB" : "–", "")}
  </div>`;
  box.querySelectorAll<HTMLElement>(".adm").forEach((a) => (a.onclick = (e) => { e.preventDefault(); invoke("relaunch_as_admin").catch((x) => toast(String(x))); }));
  const limitDone = async () => {
    const lim = await invoke<number | null>("limit_restore_space");
    if (lim !== null && h.system_total && lim > (h.system_total / 100) * (RESTORE_PCT + 1))
      return `Windows ha tenuto un limite di ${limitText(lim, h.system_total)}: forse lo impone un'altra impostazione di ripristino.`;
    return `✓ Punti di ripristino limitati al ${RESTORE_PCT}% del disco`;
  };
  const acts: Record<string, [string, string, () => Promise<unknown>]> = {
    recycle: ["Svuotare il Cestino?", "✓ Cestino svuotato", () => invoke("empty_recycle_bin")],
    hreduce: ["Ridurre il file di ibernazione? «Iberna» sparisce dal menu.", "✓ Ibernazione ridotta: l'avvio rapido resta", () => invoke("reduce_hibernation")],
    hiber: ["Spegnere l'ibernazione e l'avvio rapido?", "✓ Ibernazione spenta", () => invoke("disable_hibernation")],
    rlimit: [`Limitare i punti di ripristino al ${RESTORE_PCT}% del disco?`, "", limitDone],
    restore: ["Eliminare i punti di ripristino vecchi?", "✓ Punti di ripristino vecchi eliminati", () => invoke("delete_old_restore_points")],
  };
  box.querySelectorAll<HTMLButtonElement>("[data-act]").forEach((b) => {
    const [q, ok, run] = acts[b.dataset.act!];
    b.onclick = () => {
      const wrap = b.parentElement!;
      wrap.innerHTML = `<span>${q} <button class="btn danger">Sì</button> <button class="btn">No</button></span>`;
      const [yes, no] = wrap.querySelectorAll("button");
      no.onclick = () => renderHidden();
      yes.onclick = async () => {
        yes.disabled = true;
        try { const r = await run(); toast(ok || String(r)); } catch (e) { toast(String(e)); }
        renderHidden();
      };
    };
  });
}

// ---------- Foto e video delle chat (solo misura) ----------
type AppMedia = { id: string; name: string; path: string; size: number; how: string };
async function renderAppMedia() {
  const list = await invoke<AppMedia[]>("app_media").catch(() => [] as AppMedia[]);
  const box = app.querySelector<HTMLElement>("#appmedia");
  if (!box || !list.length) return;
  box.innerHTML = `<h3>💬 Chat e app: file che non sono cache · ${human(list.reduce((a, m) => a + m.size, 0))}</h3>
    <div class="muted" style="margin:-4px 0 10px">Qui non pulisco da solo: sono foto, video e file delle tue app. Ti dico quanto pesano e come liberarli in sicurezza.</div>
    <div class="list">${list.map((m) => `<div class="row"><span style="font-size:22px">${m.id.startsWith("telegram") ? "✈️" : m.id === "whatsapp" ? "💬" : "☁️"}</span>
      <div class="main"><div class="t">${esc(m.name)}</div><div class="muted">${esc(m.how)}</div></div>
      <div class="num">${human(m.size)}</div><button class="btn" data-open="${m.id}">📂 Apri cartella</button></div>`).join("")}</div>`;
  box.querySelectorAll<HTMLButtonElement>("[data-open]").forEach((b) => (b.onclick = () => invoke("open_app_folder", { id: b.dataset.open }).catch((e) => toast(String(e)))));
}

// ---------- Mangia-spazio di Windows ----------
type HogAction = { id: string; label: string; confirm: string; needs_admin: boolean; slow: boolean; opens_settings: boolean };
type Hog = { id: string; name: string; bytes: number | null; freeable: number | null; level: "ok" | "info" | "warn" | "bad"; text: string; action: HogAction | null };
const HOG_DOT: Record<string, string> = { ok: "#4ade80", info: "#7dd3fc", warn: "#fbbf24", bad: "#f87171" };
let hogsCache: Hog[] | null = null;
async function renderHogs(reload = false) {
  const box = app.querySelector<HTMLElement>("#hogs");
  if (!box) return;
  if (!hogsCache || reload) hogsCache = await invoke<Hog[]>("windows_hogs");
  const admin = await invoke<boolean>("is_admin");
  if (!app.querySelector("#hogs")) return;
  const hogs = hogsCache;
  const freeable = hogs.reduce((a, h) => a + (h.action && !h.action.opens_settings ? h.freeable ?? 0 : 0), 0);
  box.innerHTML = `<h3>🐘 Mangia-spazio di Windows${freeable ? ` · fino a ${human(freeable)} da liberare` : ""}</h3>
    <div class="muted" style="margin:-4px 0 10px">Guasti e sprechi noti di Windows. Uso solo i comandi ufficiali di Microsoft, e sempre dopo la tua conferma.</div>
    <div class="list">${hogs.map((h) => `<div class="row hog" data-id="${h.id}">
      <span class="hogdot" style="background:${HOG_DOT[h.level]}"></span>
      <div class="main"><div class="t">${esc(h.name)}${h.bytes !== null ? ` · ${human(h.bytes)}` : ""}</div><div class="muted">${esc(h.text)}</div></div>
      <div class="hogact">${h.action ? (h.action.needs_admin && !admin
        ? `<a href="#" class="adm">Apri come amministratore</a>`
        : `<button class="btn ${h.action.opens_settings ? "" : "primary"}" data-act="${h.action.id}">${esc(h.action.label)}</button>`) : ""}</div>
    </div>`).join("")}</div>
    <div class="toolbar"><button class="btn" id="hogsre">↻ Ricontrolla</button></div>`;
  box.querySelector<HTMLButtonElement>("#hogsre")!.onclick = () => { box.querySelector<HTMLElement>(".list")!.style.opacity = "0.5"; renderHogs(true); };
  box.querySelectorAll<HTMLElement>(".adm").forEach((a) => (a.onclick = (e) => { e.preventDefault(); invoke("relaunch_as_admin").catch((x) => toast(String(x))); }));
  box.querySelectorAll<HTMLButtonElement>("[data-act]").forEach((b) => {
    const h = hogs.find((x) => x.action?.id === b.dataset.act)!;
    const act = h.action!;
    b.onclick = async () => {
      if (act.id === "open_programs") return goTab("programmi", true);
      if (act.opens_settings) { invoke("run_hog_action", { id: act.id }).catch((e) => toast(String(e))); return; }
      const cell = b.parentElement!;
      cell.innerHTML = `<div class="hogask">${esc(act.confirm)}<div><button class="btn danger" data-y>Sì</button> <button class="btn" data-n>No</button></div></div>`;
      cell.querySelector<HTMLButtonElement>("[data-n]")!.onclick = () => renderHogs();
      cell.querySelector<HTMLButtonElement>("[data-y]")!.onclick = async () => {
        cell.innerHTML = `<span class="muted">${act.slow ? "⏳ In corso, può durare diversi minuti…" : "⏳ In corso…"}</span>`;
        try { toast("✓ " + await invoke<string>("run_hog_action", { id: act.id })); } catch (e) { toast(String(e)); }
        renderHogs(true);
      };
    };
  });
}

async function updateAdminButton() {
  const el = document.querySelector<HTMLElement>("#admin")!;
  if (await invoke<boolean>("is_admin")) { el.innerHTML = `<button disabled title="Stai usando SpazioLibero come amministratore" style="cursor:default;color:var(--green)"><span class="ico">🛡️</span><span class="lbl">Amministratore attivo</span></button>`; return; }
  el.innerHTML = `<button title="Apri come amministratore: serve per pulire le cache di sistema, i punti di ripristino e vedere l'ultimo uso dei programmi"><span class="ico">🛡️</span><span class="lbl">Apri come amministratore</span></button>`;
  el.querySelector("button")!.onclick = () => invoke("relaunch_as_admin").catch((x) => toast(String(x)));
}
updateAdminButton();

// ---------- Pulizia cache ----------
async function showCleaner() {
  app.innerHTML = `<h2>Pulisci file inutili</h2><div class="sub">Sto misurando… non elimino nulla.</div><div class="loader indet"><div></div></div>`;
  const reports = (await invoke<CacheReport[]>("cache_report")).filter((r) => r.found);
  if (current !== "pulizia") return;
  const total = reports.reduce((a, r) => a + r.size, 0);
  app.innerHTML = `<h2>Pulisci file inutili</h2><div class="sub">File temporanei e copie di riserva dei programmi (cache). Si eliminano senza problemi: i programmi li ricreano quando servono.</div>
    <div class="hero"><div><div class="muted">Puoi liberare fino a</div><div class="bignum">${human(total)}</div>${concrete(total) ? `<div class="muted">= ${concrete(total)}</div>` : ""}</div>
      <span style="flex:1"></span><button class="btn primary" id="clean">🧹 Pulisci ora</button><button class="btn" id="remeasure">↻ Ricalcola</button></div>
    <div class="muted" style="margin-bottom:10px"><span class="dot safe" style="display:inline-block"></span> sicuro da eliminare &nbsp; <span class="dot caution" style="display:inline-block"></span> sicuro, ma leggi l'effetto: va nel Cestino e per 7 giorni puoi rimetterlo a posto</div>
    <div class="list">${reports.map((r) => `<label class="row">
      <input type="checkbox" data-id="${r.id}" ${r.safety === "safe" && r.size > 0 && !r.running ? "checked" : ""} ${r.size === 0 || r.running ? "disabled" : ""}>
      <span class="dot ${r.safety}"></span>
      <div class="main"><div class="t">${esc(r.name)}</div><div class="muted">${esc(r.description)}${r.close_app ? (r.running ? ` <b style="color:var(--amber)">⚠️ ${esc(r.close_app)} è aperto: chiudilo e premi «Ricalcola».</b>` : ` Chiudi ${esc(r.close_app)} prima di pulire.`) : ""}${r.needs_admin ? " Serve l'amministratore per pulire tutto." : ""}</div></div>
      <div class="num">${human(r.size)}<div class="muted">${num(r.files)} file</div></div></label>`).join("")}</div>
    <div id="appmedia"></div>
    <div id="hidden"><h3>🕵️ Spazio nascosto di Windows</h3><div class="loader indet"><div></div></div></div>
    <div id="hogs"><h3>🐘 Mangia-spazio di Windows</h3><div class="muted">Controllo i guasti e gli sprechi più comuni di Windows…</div><div class="loader indet"><div></div></div></div>`;
  renderHidden();
  renderHogs();
  renderAppMedia();
  app.querySelector<HTMLButtonElement>("#remeasure")!.onclick = showCleaner;
  app.querySelector<HTMLButtonElement>("#clean")!.onclick = async () => {
    const ids = [...app.querySelectorAll<HTMLInputElement>("input[data-id]:checked")].map((i) => i.dataset.id!);
    if (!ids.length) return toast("Nessuna voce selezionata");
    app.querySelector<HTMLButtonElement>("#clean")!.disabled = true;
    const res = await invoke<CleanResult[]>("clean_caches", { ids });
    const freed = res.reduce((a, r) => a + r.freed, 0);
    const inBin = res.reduce((a, r) => a + (r.in_bin ?? 0), 0);
    const skipped = res.reduce((a, r) => a + r.skipped_files, 0);
    const blocked = res.filter((r) => r.blocked).map((r) => r.blocked);
    toast(`✓ Liberati ${human(freed)}.` + (blocked.length ? ` Non ho pulito ${blocked.join(", ")} perché aperto.` : "") + (inBin ? ` ${human(inBin)} sono nel Cestino: per 7 giorni puoi rimetterli a posto, poi si svuotano da soli.` : "") + (skipped ? ` ${num(skipped)} file saltati perché in uso o protetti.` : ""));
    showCleaner();
  };
}

// ---------- Programmi installati ----------
type Program = { id: string; name: string; version: string; publisher: string; size: number; installed: number; last_used: number; location: string; drive: string; can_uninstall: boolean };
let progDrive = "";
let programs: Program[] | null = null;
let progSort = "size";
let progFilter = "";
const DAY = 86400;
function ago(t: number): string {
  if (!t) return "";
  const d = Math.floor((Date.now() / 1000 - t) / DAY);
  if (d < 1) return "oggi";
  if (d < 2) return "ieri";
  if (d < 60) return `${d} giorni fa`;
  if (d < 730) return `${Math.floor(d / 30)} mesi fa`;
  return `${Math.floor(d / 365)} anni fa`;
}
async function showPrograms(reload = false) {
  if (!programs || reload) {
    app.innerHTML = `<h2>Programmi installati</h2><div class="sub">Leggo l'elenco dei programmi…</div><div class="loader indet"><div></div></div>`;
    programs = await invoke<Program[]>("list_programs");
    if (current !== "programmi") return;
  }
  const knownLast = programs.some((p) => p.last_used > 0);
  const now = Date.now() / 1000;
  const unused = programs.filter((p) => p.last_used > 0 && now - p.last_used > 180 * DAY);
  if (!drives.length) drives = await invoke<Drive[]>("list_drives");
  await loadCompressed();
  const driveOf = (p: Program) => drives.find((d) => norm(d.path) === norm(p.drive));
  const usedDrives = [...new Set(programs.map((p) => p.drive).filter(Boolean))].sort();
  let list = programs.filter((p) => (!progFilter || (p.name + " " + p.publisher).toLowerCase().includes(progFilter.toLowerCase())) && (!progDrive || p.drive === progDrive));
  if (progSort === "name") list = [...list].sort((a, b) => a.name.localeCompare(b.name));
  if (progSort === "used") list = [...list].sort((a, b) => (a.last_used || 9e12) - (b.last_used || 9e12));
  if (progSort === "installed") list = [...list].sort((a, b) => b.installed - a.installed);
  const total = programs.reduce((a, p) => a + p.size, 0);
  const max = Math.max(...programs.map((p) => p.size), 1);
  app.innerHTML = `<h2>Programmi installati</h2><div class="sub">I programmi che pesano di più sono in cima. Disinstalla quelli che non usi: si apre il disinstallatore ufficiale del programma.</div>
    <div class="hero"><div><div class="muted">${programs.length} ${programs.length === 1 ? "programma occupa" : "programmi occupano"}</div><div class="bignum">${human(total)}</div></div>
      ${unused.length ? `<div style="margin-left:24px"><div class="muted">Non usati da più di 6 mesi</div><div class="bignum" style="color:var(--amber)">${unused.length} · ${human(unused.reduce((a, p) => a + p.size, 0))}</div></div>` : ""}
      <span style="flex:1"></span><button class="btn" id="reload">↻ Aggiorna elenco</button></div>
    ${knownLast ? "" : `<div class="muted" style="margin-bottom:10px">ℹ️ Per vedere quando hai usato ogni programma l'ultima volta, apri SpazioLibero come amministratore.</div>`}
    <div class="toolbar"><input type="text" id="q" placeholder="🔎 Cerca un programma…" value="${esc(progFilter)}" size="30">
      <select id="pdrive"><option value="">Tutti i dischi</option>${usedDrives.map((d) => { const dd = drives.find((x) => norm(x.path) === norm(d)); return `<option value="${esc(d)}" ${d === progDrive ? "selected" : ""}>${esc(d.replace(/\\$/, ""))} ${mediaLabel(dd) ? "· " + mediaLabel(dd) : ""} (${programs!.filter((p) => p.drive === d).length})</option>`; }).join("")}</select>
      <select id="sort"><option value="size">Ordina: più pesanti</option><option value="used">Ordina: usati meno di recente</option><option value="installed">Ordina: installati di recente</option><option value="name">Ordina: nome</option></select></div>
    <div class="list">${list.map((p) => {
      const old = p.last_used > 0 && now - p.last_used > 180 * DAY;
      return `<div class="row">
        <div class="ic" style="width:40px;height:40px;border-radius:10px;display:grid;place-items:center;background:#60a5fa22;font-size:20px;flex-shrink:0">📦</div>
        <div class="main"><div class="t">${esc(p.name)} <span class="muted">${esc(p.version)}</span></div>
          <div class="muted">${p.drive ? `<span class="dbadge ${driveOf(p)?.media ?? ""}">${driveOf(p)?.media === "hdd" ? "🖴" : driveOf(p)?.kind === "removable" || driveOf(p)?.media === "usb" ? "🔌" : "💽"} ${esc(p.drive.replace(/\\$/, ""))}${mediaLabel(driveOf(p)) ? " · " + mediaLabel(driveOf(p)) : ""}</span> ` : ""}${esc(p.publisher || "Editore sconosciuto")}${p.installed ? ` · installato il ${date(p.installed)}` : ""}${p.last_used ? ` · <span style="color:${old ? "var(--amber)" : "inherit"}">usato ${ago(p.last_used)}</span>` : ""}</div>
          <div class="share" style="height:4px;background:#0b1020;border-radius:99px;margin-top:6px;max-width:320px"><div style="height:100%;border-radius:99px;width:${(p.size / max) * 100}%;background:linear-gradient(90deg,#60a5fa,#a78bfa)"></div></div></div>
        <div class="num">${p.size ? human(p.size) : `<span class="muted">?</span>`}</div>
        <div class="btns">${p.location && p.size > 500e6 ? `<button class="btn" data-zip="${esc(p.location)}" data-name="${esc(p.name)}" title="Compressione di Windows: il programma funziona come prima e occupa meno.">${isCompressed(p.location) ? "🗜️ Compresso" : "🗜️ Comprimi"}</button>` : ""}
        ${p.can_uninstall ? `<button class="btn" data-un="${esc(p.id)}" data-name="${esc(p.name)}">🗑️ Disinstalla</button>` : `<span class="muted" style="width:110px">—</span>`}</div>
      </div>`;
    }).join("")}</div>
    <div class="muted">Le app del Microsoft Store si gestiscono da Impostazioni › App.</div>`;
  const sort = app.querySelector<HTMLSelectElement>("#sort")!;
  sort.value = progSort;
  sort.onchange = () => { progSort = sort.value; showPrograms(); };
  const pd = app.querySelector<HTMLSelectElement>("#pdrive")!;
  pd.onchange = () => { progDrive = pd.value; showPrograms(); };
  const q = app.querySelector<HTMLInputElement>("#q")!;
  q.oninput = () => { progFilter = q.value; clearTimeout((q as any).t); (q as any).t = setTimeout(() => { showPrograms(); const n = app.querySelector<HTMLInputElement>("#q")!; n.focus(); n.setSelectionRange(n.value.length, n.value.length); }, 250); };
  app.querySelector<HTMLButtonElement>("#reload")!.onclick = () => showPrograms(true);
  app.querySelectorAll<HTMLButtonElement>("[data-zip]").forEach((b) => (b.onclick = () => compressDialog(b.dataset.zip!, b.dataset.name!, () => showPrograms(true))));
  app.querySelectorAll<HTMLButtonElement>("[data-un]").forEach((b) => {
    b.onclick = () => {
      const cell = b.parentElement!;
      const orig = b.outerHTML;
      b.outerHTML = `<span>Disinstallare? <button class="btn danger" data-yes>Sì</button> <button class="btn" data-no>No</button></span>`;
      cell.querySelector<HTMLButtonElement>("[data-no]")!.onclick = () => showPrograms();
      cell.querySelector<HTMLButtonElement>("[data-yes]")!.onclick = async () => {
        try {
          await invoke("uninstall_program", { id: b.dataset.un });
          toast(`Si è aperto il disinstallatore di ${b.dataset.name}. Segui i suoi passaggi, poi premi "Aggiorna elenco".`);
        } catch (e) { toast(String(e)); }
        showPrograms();
      };
      void orig;
    };
  });
}

// ---------- Comprimi invece di cancellare ----------
type CompressInfo = { size: number; on_disk: number; after: number; direct_storage: boolean; blocked: string; ours: boolean };
type CompressStatus = { size: number; on_disk: number; files: number; plain: number };
let compressedList: string[] | null = null;
async function loadCompressed(): Promise<string[]> {
  if (!compressedList) compressedList = await invoke<string[]>("compressed_folders").catch(() => []);
  return compressedList;
}
const isCompressed = (p: string) => (compressedList ?? []).some((c) => norm(c) === norm(p));

/** Stima, conferma e compressione (o decompressione) di una cartella. */
function compressDialog(path: string, name: string, after: () => void) {
  const overlay = document.createElement("div");
  overlay.className = "overlay";
  overlay.innerHTML = `<div class="scanbox" style="min-width:440px"><div class="bignum" style="font-size:30px;white-space:nowrap">🗜️</div><div class="loader indet"><div></div></div><div class="muted">Stimo quanto si può comprimere «${esc(name)}»…</div></div>`;
  document.body.appendChild(overlay);
  const close = () => overlay.remove();
  invoke<CompressInfo>("compress_estimate", { path }).then((c) => {
    const saving = Math.max(0, c.on_disk - c.after);
    const small = saving < 200e6 || saving < c.on_disk * 0.05;
    overlay.innerHTML = `<div class="scanbox" style="max-width:540px;text-align:left">
      <h3 style="margin-top:0">🗜️ Comprimi «${esc(name)}»</h3>
      <div class="muted" style="overflow-wrap:anywhere">${esc(path)}</div>
      <div class="hero" style="margin:12px 0"><div><div class="muted">Ora occupa</div><div class="bignum" style="font-size:30px;white-space:nowrap">${human(c.on_disk)}</div></div>
        ${c.blocked ? "" : `<div style="margin-left:22px"><div class="muted">Compressa, circa</div><div class="bignum" style="font-size:30px;white-space:nowrap;color:var(--green, #4ade80)">${human(c.after)}</div></div>
        <div style="margin-left:22px"><div class="muted">Liberi</div><div class="bignum" style="font-size:30px;white-space:nowrap">${human(saving)}</div></div>`}</div>
      ${c.blocked ? `<div style="color:var(--amber)">${esc(c.blocked)}</div>`
        : `<ul class="muted" style="margin:0 0 0 18px;padding:0;line-height:1.6">
          <li>I file restano usabili come prima: Windows li decomprime al volo.</li>
          <li>Ci vuole qualche minuto e il PC lavora un po' di più mentre comprimo. Chiudi il gioco o il programma.</li>
          <li>Se un gioco non riesce più ad aggiornarsi, torna qui e premi «Decomprimi».</li>
          <li>La pulizia automatica ricomprime da sola i file nuovi dopo gli aggiornamenti.</li>
          ${small ? `<li style="color:var(--amber)">Il guadagno è piccolo: questi file sono già compressi di loro.</li>` : ""}</ul>`}
      <div class="muted" style="margin-top:8px">La stima legge un campione dei file: il risultato vero può cambiare un po'.</div>
      <div class="actions" style="margin-top:16px;justify-content:flex-end">
        ${c.ours ? `<button class="btn" id="un">Decomprimi</button>` : ""}<button class="btn" id="no">${c.blocked ? "Chiudi" : "Annulla"}</button>
        ${c.blocked ? "" : `<button class="btn primary" id="yes">Comprimi</button>`}</div></div>`;
    overlay.querySelector<HTMLButtonElement>("#no")!.onclick = close;
    const run = async (on: boolean) => {
      overlay.innerHTML = `<div class="scanbox" style="min-width:440px"><div class="bignum" style="font-size:30px;white-space:nowrap">🗜️</div><div class="loader indet"><div></div></div><div class="muted">${on ? "Comprimo" : "Decomprimo"} «${esc(name)}»… può volerci qualche minuto.</div></div>`;
      try {
        const s = await invoke<CompressStatus>("compress_folder", { path, on });
        compressedList = null;
        toast(on ? `✓ «${name}» compressa: ora occupa ${human(s.on_disk)} (liberati ${human(Math.max(0, c.on_disk - s.on_disk))}).` : `✓ «${name}» decompressa: ora occupa ${human(s.on_disk)}.`);
      } catch (e) { toast(String(e)); }
      close();
      after();
    };
    overlay.querySelector<HTMLButtonElement>("#yes")?.addEventListener("click", () => run(true));
    overlay.querySelector<HTMLButtonElement>("#un")?.addEventListener("click", () => run(false));
  }).catch((e) => { toast(String(e)); close(); });
}

// ---------- Giochi ----------
type Game = { launcher: "steam" | "epic"; id: string; name: string; path: string; size: number; drive: string; last_played: number; played_source: string; shader_bytes: number };
let games: Game[] | null = null;
let gameSort = "size";
const UNPLAYED_DAYS = 90;
async function showGames(reload = false) {
  const head = `<h2>Giochi</h2><div class="sub">I giochi di Steam ed Epic, dal più pesante. Per disinstallarli o spostarli su un altro disco ti porto nel launcher: così salvataggi e aggiornamenti restano a posto.</div>`;
  if (!games || reload) {
    app.innerHTML = `${head}<div class="loader indet"><div></div></div>`;
    games = await invoke<Game[]>("list_games");
    if (current !== "giochi") return;
  }
  if (!drives.length) drives = await invoke<Drive[]>("list_drives");
  await loadCompressed();
  if (!games.length) {
    app.innerHTML = `${head}<div class="scanbox"><div class="bignum">🎮</div><div class="muted">Non ho trovato giochi di Steam o Epic su questo PC.</div></div>`;
    return;
  }
  const now = Date.now() / 1000;
  const unplayed = (g: Game) => g.last_played > 0 && now - g.last_played > UNPLAYED_DAYS * DAY;
  const old = games.filter(unplayed);
  const driveOf = (g: Game) => drives.find((d) => norm(d.path) === norm(g.drive));
  const hdd = drives.find((d) => d.kind === "fixed" && d.media === "hdd");
  const shaders = games.reduce((a, g) => a + g.shader_bytes, 0);
  const noDate = games.some((g) => !g.last_played);
  let list = [...games];
  if (gameSort === "played") list.sort((a, b) => (a.last_played || 9e12) - (b.last_played || 9e12));
  if (gameSort === "name") list.sort((a, b) => a.name.localeCompare(b.name));
  const max = Math.max(...games.map((g) => g.size), 1);
  app.innerHTML = `${head}
    <div class="hero"><div><div class="muted">${games.length} ${games.length === 1 ? "gioco occupa" : "giochi occupano"}</div><div class="bignum">${human(games.reduce((a, g) => a + g.size, 0))}</div></div>
      ${old.length ? `<div style="margin-left:24px"><div class="muted">Non giocati da più di 3 mesi</div><div class="bignum" style="color:var(--amber)">${old.length} · ${human(old.reduce((a, g) => a + g.size, 0))}</div></div>` : ""}
      <span style="flex:1"></span><button class="btn" id="reload">↻ Aggiorna</button></div>
    ${noDate ? `<div class="muted" style="margin-bottom:10px">ℹ️ Steam registra l'ultima partita; per gli altri giochi la vedo solo aprendo SpazioLibero come amministratore.</div>` : ""}
    <div class="toolbar"><select id="gsort"><option value="size">Ordina: più pesanti</option><option value="played">Ordina: giocati meno di recente</option><option value="name">Ordina: nome</option></select>
      <span style="flex:1"></span>${shaders ? `<span class="muted">Cache shader dei giochi: ${human(shaders)}</span><button class="btn" id="shaders">🧹 Pulisci cache shader</button>` : ""}</div>
    <div class="list">${list.map((g) => {
      const d = driveOf(g), o = unplayed(g);
      const ssdHint = o && d?.media === "ssd" && hdd && norm(hdd.path) !== norm(g.drive) && g.size > 10e9;
      const played = g.last_played ? `<span style="color:${o ? "var(--amber)" : "inherit"}">${g.played_source === "avvio" ? "avviato" : "giocato"} ${ago(g.last_played)}</span>` : "ultima partita sconosciuta";
      return `<div class="row">
        <div class="ic" style="width:40px;height:40px;border-radius:10px;display:grid;place-items:center;background:${g.launcher === "steam" ? "#60a5fa22" : "#a78bfa22"};font-size:20px;flex-shrink:0">🎮</div>
        <div class="main"><div class="t">${esc(g.name)} <span class="muted">${g.launcher === "steam" ? "Steam" : "Epic"}</span></div>
          <div class="muted">${g.drive ? `<span class="dbadge ${d?.media ?? ""}">${d?.media === "hdd" ? "🖴" : "💽"} ${esc(g.drive.replace(/\\$/, ""))}${mediaLabel(d) ? " · " + mediaLabel(d) : ""}</span> ` : ""}${played}</div>
          ${ssdHint ? `<div class="muted" style="color:var(--amber)">Non ci giochi da mesi ed è sull'SSD: puoi spostarlo su ${esc(hdd!.path.replace(/\\$/, ""))} (disco meccanico) dal launcher.</div>` : ""}
          <div class="share" style="height:4px;background:#0b1020;border-radius:99px;margin-top:6px;max-width:320px"><div style="height:100%;border-radius:99px;width:${(g.size / max) * 100}%;background:linear-gradient(90deg,#60a5fa,#a78bfa)"></div></div></div>
        <div class="num">${human(g.size)}</div>
        <div class="btns"><button class="btn" data-zip="${esc(g.path)}" data-name="${esc(g.name)}" title="Compressione di Windows: il gioco resta giocabile e occupa meno.">${isCompressed(g.path) ? "🗜️ Compresso" : "🗜️ Comprimi"}</button><button class="btn" data-g="${esc(g.id)}" data-l="${g.launcher}" data-a="move">${g.launcher === "steam" ? "Sposta…" : "Apri Epic"}</button>
          ${g.launcher === "steam" ? `<button class="btn" data-g="${esc(g.id)}" data-l="steam" data-a="uninstall">🗑️ Disinstalla</button>` : ""}</div>
      </div>`;
    }).join("")}</div>
    <div class="muted">Steam: <b>Sposta…</b> apre la pagina del gioco: ⚙️ › Proprietà › File installati › Sposta cartella. Epic: Libreria › ⋯ › Gestisci › Sposta o Disinstalla. Xbox e Game Pass non si leggono: gestiscili dall'app Xbox.</div>`;
  const gs = app.querySelector<HTMLSelectElement>("#gsort")!;
  gs.value = gameSort;
  gs.onchange = () => { gameSort = gs.value; showGames(); };
  app.querySelector<HTMLButtonElement>("#reload")!.onclick = () => showGames(true);
  app.querySelector<HTMLButtonElement>("#shaders")?.addEventListener("click", async () => {
    const r = await invoke<CleanResult[]>("clean_caches", { ids: ["steam", "directx_shader"] }).catch((e) => { toast(String(e)); return [] as CleanResult[]; });
    const freed = r.reduce((a, x) => a + x.freed + x.in_bin, 0);
    const blocked = r.find((x) => x.blocked)?.blocked;
    toast(`✓ Cache shader pulite: ${human(freed)}. I giochi le ricreano al primo avvio.` + (blocked ? ` ${blocked}` : ""));
    showGames(true);
  });
  app.querySelectorAll<HTMLButtonElement>("[data-zip]").forEach((b) => (b.onclick = () => compressDialog(b.dataset.zip!, b.dataset.name!, () => showGames(true))));
  app.querySelectorAll<HTMLButtonElement>("[data-g]").forEach((b) => {
    b.onclick = () => {
      const go = () => invoke("open_game_launcher", { launcher: b.dataset.l, id: b.dataset.g, action: b.dataset.a }).catch((e) => toast(String(e)));
      if (b.dataset.a !== "uninstall") return go();
      go();
      toast("Si è aperto Steam: conferma lì la disinstallazione, poi premi «Aggiorna».");
    };
  });
}

// ---------- Archivio su disco esterno, con catalogo (idea 18) ----------
type CandFolder = { folder: string; size: number; count: number; newest: number; videos: number; photos: number };
type CatalogHit = { name: string; original: string; dest: string; size: number; modified: number; disk_label: string; disk_serial: number; archived: number; connected: string; thumb_data: string };
type CatalogInfo = { count: number; bytes: number; disks: string[]; hits: CatalogHit[] };
let archQuery = "";
let archSrc = "";
let archDest = "";
let archYears = 2;
let archCands: CandFolder[] | null = null;
const archSel = new Set<string>();
async function showArchive() {
  const [info] = await Promise.all([invoke<CatalogInfo>("catalog_search", { query: archQuery }), loadHealth(), refreshScans()]);
  drives = await invoke<Drive[]>("list_drives");
  if (current !== "archivio") return;
  const L = (d: string) => esc(d.replace(/\\$/, ""));
  const sources = drives.filter((d) => d.kind === "fixed" && scans.some((s) => norm(s.root).startsWith(norm(d.path))));
  if (!archSrc || !sources.some((d) => d.path === archSrc)) archSrc = sources.find((d) => d.media !== "usb")?.path ?? sources[0]?.path ?? "";
  const targets = drives.filter((d) => d.path !== archSrc && d.kind !== "cdrom" && d.kind !== "network")
    .sort((a, b) => Number(b.kind === "removable" || b.media === "usb") - Number(a.kind === "removable" || a.media === "usb"));
  if (!archDest || !targets.some((d) => d.path === archDest)) archDest = targets[0]?.path ?? "";
  const dest = drives.find((d) => d.path === archDest);
  const stick = dest && (dest.media === "usb" || dest.media === "sd" || dest.kind === "removable") && dest.total < 300e9;
  const chosen = (archCands ?? []).filter((c) => archSel.has(c.folder));
  const sum = chosen.reduce((a, c) => a + c.size, 0), cnt = chosen.reduce((a, c) => a + c.count, 0);
  app.innerHTML = `<h2>Archivio esterno</h2><div class="sub">Sposta foto e video vecchi su un disco esterno e ritrovali sempre: il catalogo resta sul PC anche quando il disco è scollegato.</div>
    <h3>🔎 Cerca nell'archivio</h3>
    <div class="toolbar"><input type="text" id="aq" placeholder="es. matrimonio, 2018, vacanze…" value="${esc(archQuery)}" size="34">
      <span class="muted">${info.count ? `${num(info.count)} file · ${human(info.bytes)} su ${info.disks.map(esc).join(", ")}` : "L'archivio è vuoto: archivia qualcosa qui sotto."}</span></div>
    ${archQuery.trim() ? `<div class="list" style="margin-bottom:22px">${info.hits.length ? info.hits.map((h, i) => {
      const folder = h.dest.split("\\").slice(2, -1).join("\\") || "Archivio SpazioLibero";
      return `<div class="row">${h.thumb_data ? `<img src="${h.thumb_data}" style="width:48px;height:48px;object-fit:cover;border-radius:8px">` : `<span style="font-size:26px;width:48px;text-align:center">${/\.(mp4|mov|mkv|avi|wmv|m4v)$/i.test(h.name) ? "🎬" : "🖼️"}</span>`}
        <div class="main"><div class="t">${esc(h.name)}</div><div class="muted">sul disco <b>${esc(h.disk_label)}</b>, cartella ${esc(folder)} · ${date(h.modified)}</div></div>
        <div class="num">${human(h.size)}</div>
        <div class="btns">${h.connected ? `<span class="dbadge ssd">collegato (${L(h.connected)})</span><button class="btn" data-open="${i}">📂 Mostra</button>` : `<span class="muted">scollegato</span>`}</div></div>`;
    }).join("") : `<div class="row"><div class="main muted">Niente con «${esc(archQuery)}» nell'archivio.</div></div>`}</div>` : ""}
    <h3 style="margin-top:22px">📦 Archivia foto e video vecchi</h3>
    ${!sources.length ? `<div class="muted">Prima analizza il disco da liberare in <a href="#" id="toexp">Esplora i dischi</a>: poi ti propongo le cartelle con foto e video vecchi.</div>`
      : !targets.length ? `<div class="muted">Collega un disco esterno (o una chiavetta) e premi <a href="#" id="again">Aggiorna</a>.</div>`
      : `<div class="toolbar">
        <span class="muted">Libera</span><select id="asrc">${sources.map((d) => `<option value="${esc(d.path)}" ${d.path === archSrc ? "selected" : ""}>${L(d.path)} · ${human(d.free)} liberi</option>`).join("")}</select>
        <span class="muted">file non toccati da</span><select id="ayears">${[1, 2, 3, 5].map((y) => `<option value="${y}" ${y === archYears ? "selected" : ""}>${y} ${y === 1 ? "anno" : "anni"}</option>`).join("")}</select>
        <span class="muted">sul disco</span><select id="adest">${targets.map((d) => `<option value="${esc(d.path)}" ${d.path === archDest ? "selected" : ""}>${esc(d.label || "Disco")} (${L(d.path)}) · ${human(d.free)} liberi</option>`).join("")}</select></div>
      ${dest && healthWarning(dest.path) ? `<div class="hwarn" style="margin-bottom:8px">⚠️ ${esc(healthWarning(dest.path))}</div>` : ""}
      ${dest && dest.kind === "fixed" && dest.media !== "usb" ? `<div class="muted" style="margin-bottom:8px">ℹ️ ${L(dest.path)} è un disco interno: va bene, ma se si guasta il PC perdi anche l'archivio. Meglio un disco esterno.</div>` : ""}
      ${stick ? `<div class="hwarn" style="margin-bottom:8px">⚠️ Una sola copia su una chiavetta è fragile: meglio un disco esterno vero, o tieni una seconda copia.</div>` : ""}
      <div id="acands">${archCands === null ? `<div class="loader indet"><div></div></div>` : !archCands.length ? `<div class="muted">Nessuna cartella con foto o video più vecchi di ${archYears} ${archYears === 1 ? "anno" : "anni"} (almeno 50 MB).</div>`
        : `<div class="list">${archCands.map((c) => `<label class="row"><input type="checkbox" data-f="${esc(c.folder)}" ${archSel.has(c.folder) ? "checked" : ""}>
          <span style="font-size:22px">${c.videos >= c.photos ? "🎬" : "🖼️"}</span>
          <div class="main"><div class="t" style="overflow-wrap:anywhere">${esc(c.folder)}</div><div class="muted">${c.videos ? `${num(c.videos)} video ` : ""}${c.photos ? `${num(c.photos)} foto ` : ""}· il più recente del ${date(c.newest)}</div></div>
          <div class="num">${human(c.size)}</div></label>`).join("")}</div>
        <div class="toolbar plan-go"><button class="btn primary big" id="arun" ${cnt ? "" : "disabled"}>📦 Archivia ${num(cnt)} file (${human(sum)})</button>
          <span class="muted">Copio, controllo ogni copia byte per byte, poi metto gli originali nel Cestino (7 giorni per ripensarci).</span></div>`}</div>`}`;
  const aq = app.querySelector<HTMLInputElement>("#aq")!;
  aq.oninput = () => { archQuery = aq.value; clearTimeout((aq as any).t); (aq as any).t = setTimeout(async () => { await showArchive(); const n = app.querySelector<HTMLInputElement>("#aq")!; n.focus(); n.setSelectionRange(n.value.length, n.value.length); }, 300); };
  app.querySelectorAll<HTMLButtonElement>("[data-open]").forEach((b) => (b.onclick = () => { const h = info.hits[Number(b.dataset.open)]; invoke("catalog_open", { drive: h.connected, dest: h.dest }).catch((e) => toast(String(e))); }));
  app.querySelector("#toexp")?.addEventListener("click", (e) => { e.preventDefault(); goTab("dischi", true); });
  app.querySelector("#again")?.addEventListener("click", (e) => { e.preventDefault(); showArchive(); });
  const reload = () => { archCands = null; archSel.clear(); showArchive(); };
  const sel = (id: string, f: (v: string) => void) => { const el = app.querySelector<HTMLSelectElement>(id); if (el) el.onchange = () => { f(el.value); reload(); }; };
  sel("#asrc", (v) => (archSrc = v));
  sel("#ayears", (v) => (archYears = Number(v)));
  sel("#adest", (v) => { archDest = v; });
  app.querySelectorAll<HTMLInputElement>("[data-f]").forEach((c) => (c.onchange = () => { c.checked ? archSel.add(c.dataset.f!) : archSel.delete(c.dataset.f!); showArchive(); }));
  app.querySelector<HTMLButtonElement>("#arun")?.addEventListener("click", () => confirmArchive(chosen, sum, cnt, dest!));
  if (archCands === null && archSrc && targets.length) {
    archCands = await invoke<CandFolder[]>("archive_candidates", { drive: archSrc, olderDays: archYears * 365 }).catch((e) => { toast(String(e)); return []; });
    archCands.forEach((c) => archSel.add(c.folder));
    if (current === "archivio") showArchive();
  }
}

function confirmArchive(chosen: CandFolder[], sum: number, cnt: number, dest: Drive) {
  const overlay = document.createElement("div");
  overlay.className = "overlay";
  const D = dest.path.replace(/\\$/, "");
  overlay.innerHTML = `<div class="scanbox" style="max-width:520px;text-align:left"><h3 style="margin-top:0">Archivio ${num(cnt)} file su ${esc(dest.label || "Disco")} (${esc(D)})?</h3>
    <ul class="muted" style="margin:0 0 0 18px;padding:0;line-height:1.6">
      <li>${human(sum)} da ${chosen.length} ${chosen.length === 1 ? "cartella" : "cartelle"}, nella cartella «Archivio SpazioLibero» di ${esc(D)}.</li>
      <li>Controllo ogni copia: se una non è identica, quell'originale resta dov'è.</li>
      <li>Gli originali vanno nel Cestino per 7 giorni: svuotalo per liberare subito lo spazio.</li>
      <li>Non scollegare il disco finché non ho finito.</li></ul>
    <div class="actions" style="margin-top:16px;justify-content:flex-end"><button class="btn" id="no">Annulla</button><button class="btn primary" id="yes">Archivia</button></div></div>`;
  document.body.appendChild(overlay);
  overlay.querySelector<HTMLButtonElement>("#no")!.onclick = () => overlay.remove();
  overlay.querySelector<HTMLButtonElement>("#yes")!.onclick = async () => {
    overlay.innerHTML = `<div class="scanbox" style="min-width:420px"><div class="bignum" id="mvpct">0%</div>
      <div class="loader"><div id="mvbar" style="width:0%"></div></div><div class="muted" id="mvtxt">Copio su ${esc(D)}…</div></div>`;
    const un = await listen<{ done: number; total: number; current: string }>("move-progress", (e) => {
      const p = e.payload.total ? Math.min(100, (e.payload.done / e.payload.total) * 100) : 0;
      overlay.querySelector("#mvpct")!.textContent = `${p.toFixed(0)}%`;
      (overlay.querySelector("#mvbar") as HTMLElement).style.width = `${p}%`;
      overlay.querySelector("#mvtxt")!.textContent = `${e.payload.current} · ${human(e.payload.done)} di ${human(e.payload.total)}`;
    });
    try {
      const r = await invoke<{ copied: number; bytes: number; failed: { source: string; message: string }[]; disk: string }>("archive_run",
        { drive: archSrc, folders: chosen.map((c) => c.folder), olderDays: archYears * 365, dest: dest.path });
      toast(`✓ ${num(r.copied)} file (${human(r.bytes)}) archiviati su ${r.disk}. Gli originali sono nel Cestino.` + (r.failed.length ? ` ${r.failed.length} non copiati: ${r.failed[0].message}` : ""));
    } catch (e) { toast(String(e)); }
    un();
    overlay.remove();
    archCands = null;
    archSel.clear();
    showArchive();
  };
}

// ---------- Foto e video doppi ----------
type Photo = { path: string; size: number; modified: number; width: number; height: number; thumb: string; keep: boolean };
type PGroup = { kind: "identical" | "similar"; category: string; wasted: number; items: Photo[] };
let photoRoot: string | null = null;
let photoCache = new Map<string, PGroup[]>();
let photoPreselect = true;
async function showPhotos(reload = false) {
  const media = await invoke<string[]>("media_folders");
  await refreshScans();
  const sources = [...new Set([...media, ...scans.map((s) => s.root)])];
  if (!photoRoot || !sources.includes(photoRoot)) photoRoot = sources[0] ?? null;
  if (!photoRoot) { app.innerHTML = `<h2>Foto e video doppi</h2><div class="sub">Nessuna cartella trovata.</div>`; return; }
  const label = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;
  const picker = `<select id="src">${sources.map((s) => `<option value="${esc(s)}" ${s === photoRoot ? "selected" : ""}>${esc(label(s) === s ? s : label(s) + " — " + s)}</option>`).join("")}</select>`;
  const head = `<h2>Foto e video doppi</h2><div class="sub">Trovo le copie identiche e le foto uguali salvate più volte (anche ridimensionate). La versione migliore resta, le altre le puoi spostare nel Cestino.</div>`;
  let groups = photoCache.get(photoRoot);
  if (!groups || reload) {
    app.innerHTML = `${head}<div class="toolbar">${picker}</div><div class="scanbox"><div class="bignum">Cerco…</div><div class="loader indet"><div></div></div><div class="muted">Guardo ogni foto: può richiedere un minuto se ce ne sono tante.</div></div>`;
    bindPicker();
    try { groups = await invoke<PGroup[]>("find_photos", { root: photoRoot }); } catch (e) { toast(String(e)); return; }
    photoCache.set(photoRoot, groups);
    if (current !== "foto") return;
    photoPreselect = true;
  }
  if (photoPreselect) {
    selected.clear();
    groups.forEach((g) => g.items.forEach((p) => { if (!p.keep) selected.add(p.path); }));
    photoPreselect = false;
  }
  const wasted = groups.reduce((a, g) => a + g.wasted, 0);
  app.innerHTML = `${head}
    <div class="toolbar">${picker}<button class="btn" id="again">↻ Cerca di nuovo</button><span style="flex:1"></span><span id="trashbox"></span></div>
    <div class="hero"><div><div class="muted">${groups.length} ${groups.length === 1 ? "gruppo" : "gruppi"} di doppioni</div><div class="bignum">${human(wasted)} recuperabili</div></div>
      <div class="muted" style="margin-left:20px">Ho già selezionato le copie da togliere.<br>Il bollino ⭐ indica quella che tengo.</div></div>
    ${groups.length ? "" : "<p>Nessun doppione trovato 👍</p>"}
    ${groups.map((g) => `<div class="pgroup"><div class="muted" style="margin-bottom:8px">${g.kind === "identical" ? "👯 Copie identiche" : "🪞 Foto simili"} · ${human(g.wasted)} recuperabili</div>
      <div class="pitems">${g.items.map((p) => `<label class="pitem ${selected.has(p.path) ? "sel" : ""}" title="${esc(p.path)}">
        <input type="checkbox" data-path="${esc(p.path)}" ${selected.has(p.path) ? "checked" : ""}>
        ${p.keep ? `<span class="star">⭐ tengo</span>` : ""}
        <div class="thumb">${p.thumb ? `<img src="${p.thumb}" alt="">` : `<span style="font-size:34px">${cat(g.category).ic}</span>`}</div>
        <div class="nm">${esc(label(p.path))}</div>
        <div class="muted">${human(p.size)}${p.width ? ` · ${p.width}×${p.height}` : ""}</div>
      </label>`).join("")}</div></div>`).join("")}`;
  bindPicker();
  app.querySelector<HTMLButtonElement>("#again")!.onclick = () => showPhotos(true);
  app.querySelectorAll<HTMLInputElement>("input[data-path]").forEach((cb) => {
    cb.onchange = () => { cb.checked ? selected.add(cb.dataset.path!) : selected.delete(cb.dataset.path!); cb.parentElement!.classList.toggle("sel", cb.checked); renderTrashBox(afterPhotoTrash); };
  });
  renderTrashBox(afterPhotoTrash);
}
function afterPhotoTrash() {
  // toglie dai gruppi i file spostati nel Cestino
  if (!photoRoot) return;
  const gs = photoCache.get(photoRoot) ?? [];
  invoke<ScanInfo[]>("scanned").then(() => {
    photoCache.set(photoRoot!, gs.map((g) => ({ ...g, items: g.items.filter((p) => !trashed.has(p.path)) })).filter((g) => g.items.length > 1));
    showPhotos();
  });
}
function bindPicker() {
  const s = app.querySelector<HTMLSelectElement>("#src");
  if (s) s.onchange = () => { photoRoot = s.value; photoPreselect = true; showPhotos(); };
}

// ---------- Pulizia automatica ----------
type Settings = { auto_clean: boolean; frequency: string; warn_enabled: boolean; warn_percent: number; last_run: number; last_freed: number; tray_on_close: boolean; tray_hint_shown: boolean; explorer_menu: boolean; weekly_summary: boolean; last_summary: number };
async function showSettings() {
  const st = await invoke<Settings>("get_settings");
  const targets = await invoke<string[]>("auto_clean_targets");
  if (current !== "impostazioni") return;
  app.innerHTML = `<h2>Impostazioni</h2>
    <div class="list" style="margin-bottom:22px">
      <label class="row"><input type="checkbox" id="simple" ${document.body.classList.contains("simple") ? "checked" : ""}>
        <span style="font-size:22px">🙂</span>
        <div class="main"><div class="t">Modalità semplice</div>
          <div class="muted">Nel menu restano Panoramica, Fai spazio e Cestino. Il resto lo trovi con «Altre funzioni».</div></div>
        <button class="btn" id="welcome">👋 Rivedi il benvenuto</button></label>
      <label class="row"><input type="checkbox" id="tray" ${st.tray_on_close ? "checked" : ""}>
        <span style="font-size:22px">🕒</span>
        <div class="main"><div class="t">Resta vicino all'orologio quando chiudo la finestra</div>
          <div class="muted">L'icona mostra lo spazio libero di ogni disco. Per chiudere del tutto: tasto destro sull'icona › Esci.</div></div></label>
      <label class="row"><input type="checkbox" id="xmenu" ${st.explorer_menu ? "checked" : ""}>
        <span style="font-size:22px">🖱️</span>
        <div class="main"><div class="t">«Analizza con SpazioLibero» nel tasto destro</div>
          <div class="muted">Clic destro su una cartella o un disco in Esplora file. Su Windows 11 è sotto «Mostra altre opzioni».</div></div></label>
      <label class="row"><input type="checkbox" id="weekly" ${st.weekly_summary ? "checked" : ""}>
        <span style="font-size:22px">🤖</span>
        <div class="main"><div class="t">Riassunto settimanale di Bit</div>
          <div class="muted">Una notifica a settimana: quanto sono cresciuti i dischi e dove. Bit ricorda anche i consigli che hai ignorato e i file che tieni.</div></div>
        <button class="btn" id="bitreset">Ricomincia da capo</button></label>
    </div>
    <h3>Pulizia automatica</h3><div class="sub">SpazioLibero può lavorare da solo, anche con il programma chiuso.</div>
    <div class="list">
      <label class="row"><input type="checkbox" id="auto" ${st.auto_clean ? "checked" : ""}>
        <span style="font-size:22px">🧹</span>
        <div class="main"><div class="t">Pulisci da solo i file inutili</div>
          <div class="muted">Solo le voci sicure, senza chiudere programmi: ${esc(targets.join(", "))}.</div></div>
        <select id="freq"><option value="daily">ogni giorno</option><option value="weekly">ogni settimana</option><option value="monthly">ogni mese</option></select></label>
      <label class="row"><input type="checkbox" id="warn" ${st.warn_enabled ? "checked" : ""}>
        <span style="font-size:22px">🔔</span>
        <div class="main"><div class="t">Avvisami quando un disco è quasi pieno</div>
          <div class="muted">Controllo una volta al giorno, alle 12, e ti mando una notifica di Windows.</div></div>
        <span class="muted">oltre il</span><select id="pct">${[80, 85, 90, 95].map((p) => `<option value="${p}">${p}%</option>`).join("")}</select></label>
    </div>
    <div class="hero"><div><div class="muted">Ultima pulizia automatica</div>
      <div class="bignum" style="font-size:22px">${st.last_run ? `${date(st.last_run)} · ${human(st.last_freed)} liberati` : "mai fatta"}</div></div>
      <span style="flex:1"></span><button class="btn primary" id="now">🧹 Fai una pulizia adesso</button></div>`;
  const freq = app.querySelector<HTMLSelectElement>("#freq")!, pct = app.querySelector<HTMLSelectElement>("#pct")!;
  freq.value = st.frequency; pct.value = String([80, 85, 90, 95].includes(st.warn_percent) ? st.warn_percent : 90);
  const save = async () => {
    const s: Settings = { ...st, auto_clean: app.querySelector<HTMLInputElement>("#auto")!.checked, frequency: freq.value,
      warn_enabled: app.querySelector<HTMLInputElement>("#warn")!.checked, warn_percent: Number(pct.value),
      tray_on_close: app.querySelector<HTMLInputElement>("#tray")!.checked, explorer_menu: app.querySelector<HTMLInputElement>("#xmenu")!.checked,
      weekly_summary: app.querySelector<HTMLInputElement>("#weekly")!.checked };
    try { await invoke("set_settings", { settings: s }); toast("✓ Impostazioni salvate"); } catch (e) { toast(String(e)); }
  };
  app.querySelectorAll<HTMLInputElement | HTMLSelectElement>("#auto,#warn,#freq,#pct,#tray,#xmenu,#weekly").forEach((el) => (el.onchange = save));
  const simpleBox = app.querySelector<HTMLInputElement>("#simple")!;
  simpleBox.onchange = () => { setSimple(simpleBox.checked); toast(simpleBox.checked ? "✓ Modalità semplice accesa" : "✓ Ora vedi tutte le funzioni"); };
  app.querySelector<HTMLButtonElement>("#welcome")!.onclick = (e) => { e.preventDefault(); showWelcome(); };
  app.querySelector<HTMLButtonElement>("#bitreset")!.onclick = (e) => {
    e.preventDefault();
    localStorage.removeItem("bitIgnora");
    localStorage.removeItem("bitTenuti");
    toast("✓ Bit ha dimenticato i consigli ignorati e i file che tenevi.");
    botCollect();
  };
  app.querySelector<HTMLButtonElement>("#now")!.onclick = async (e) => {
    (e.target as HTMLButtonElement).disabled = true;
    const freed = await invoke<number>("auto_clean_now");
    toast(`✓ Liberati ${human(freed)}`);
    showSettings();
  };
}

// ---------- Cestino ----------
type Trashed = { id: string; name: string; original_path: string; size: number; deleted: number; is_dir: boolean; ours: string | null; expires: number };
let binFilter = "";
const binSel = new Set<string>();
async function showBin() {
  app.innerHTML = `<h2>Cestino</h2><div class="sub">Guardo cosa c'è nel Cestino…</div><div class="loader indet"><div></div></div>`;
  const items = await invoke<Trashed[]>("recycle_list");
  if (current !== "cestino") return;
  for (const id of [...binSel]) if (!items.some((i) => i.id === id)) binSel.delete(id);
  const total = items.reduce((a, i) => a + i.size, 0);
  const ours = items.filter((i) => i.ours);
  const oursTotal = ours.reduce((a, i) => a + i.size, 0);
  const daysLeft = (t: number) => Math.max(0, Math.ceil((t - Date.now() / 1000) / 86400));
  const list = items.filter((i) => !binFilter || (i.name + " " + i.original_path).toLowerCase().includes(binFilter.toLowerCase()));
  app.innerHTML = `<h2>Cestino</h2><div class="sub">I file che hai eliminato. Puoi rimetterli dov'erano o eliminarli per sempre per liberare spazio.</div>
    <div class="hero"><div><div class="muted">${num(items.length)} ${items.length === 1 ? "elemento" : "elementi"} nel Cestino</div><div class="bignum">${human(total)}</div></div>
      ${ours.length ? `<div style="margin-left:24px"><div class="muted">Messi da SpazioLibero (Annulla per 7 giorni)</div><div class="bignum" style="color:var(--sky)">${human(oursTotal)}</div></div>` : ""}
      <span style="flex:1"></span>${items.length ? `<span id="emptybox"><button class="btn danger" id="empty">🔥 Svuota tutto</button></span>` : ""}</div>
    ${ours.length ? `<div class="muted" style="margin:-6px 0 12px">♻️ Le pulizie mettono qui le voci gialle: puoi rimetterle a posto fino a quando si svuotano da sole. Lo spazio si libera quando escono dal Cestino: se ti serve subito, selezionale e premi «Elimina per sempre».</div>` : ""}
    ${items.length ? `<div class="toolbar"><input type="text" id="bq" placeholder="🔎 Cerca nel Cestino…" value="${esc(binFilter)}" size="30">
      <span style="flex:1"></span><span id="binactions"></span></div>` : `<p>Il Cestino è vuoto 👍</p>`}
    <div class="list">${list.map((i) => `<label class="row">
      <input type="checkbox" data-id="${esc(i.id)}" ${binSel.has(i.id) ? "checked" : ""}>
      <span style="font-size:20px">${i.is_dir ? "📁" : cat(catOf(i.name)).ic}</span>
      <div class="main"><div class="t">${esc(i.name)}${i.ours ? ` <span class="ours">♻️ ${esc(i.ours)}</span>` : ""}</div><div class="muted">Era in ${esc(i.original_path.replace(/[\\/][^\\/]*$/, ""))}${i.deleted ? ` · eliminato il ${date(i.deleted)}` : ""}${i.ours ? ` · <span style="color:var(--sky)">messo da SpazioLibero, si svuota da solo ${daysLeft(i.expires) <= 1 ? "entro domani" : `tra ${daysLeft(i.expires)} giorni`}</span>` : ""}</div></div>
      <div class="num">${human(i.size)}</div></label>`).join("")}</div>`;
  const q = app.querySelector<HTMLInputElement>("#bq");
  if (q) q.oninput = () => { binFilter = q.value; clearTimeout((q as any).t); (q as any).t = setTimeout(() => { showBin().then(() => { const n = app.querySelector<HTMLInputElement>("#bq"); n?.focus(); n?.setSelectionRange(n.value.length, n.value.length); }); }, 300); };
  app.querySelectorAll<HTMLInputElement>("input[data-id]").forEach((cb) => (cb.onchange = () => { cb.checked ? binSel.add(cb.dataset.id!) : binSel.delete(cb.dataset.id!); binActions(); }));
  binActions();
  const eb = app.querySelector<HTMLElement>("#emptybox");
  app.querySelector<HTMLButtonElement>("#empty")?.addEventListener("click", () => {
    eb!.innerHTML = `Eliminare per sempre tutto il Cestino? <button class="btn danger" id="y">Sì</button> <button class="btn" id="n">No</button>`;
    eb!.querySelector<HTMLButtonElement>("#n")!.onclick = () => showBin();
    eb!.querySelector<HTMLButtonElement>("#y")!.onclick = async () => {
      try { await invoke("empty_recycle_bin"); toast(`✓ Cestino svuotato: liberati ${human(total)}`); } catch (e) { toast(String(e)); }
      binSel.clear(); showBin();
    };
  });
}
function binActions() {
  const box = app.querySelector<HTMLElement>("#binactions");
  if (!box) return;
  const n = binSel.size;
  if (!n) { box.innerHTML = ""; return; }
  box.innerHTML = `<button class="btn" id="rest">↩️ Rimetti a posto (${n})</button> <button class="btn danger" id="purge">🔥 Elimina per sempre (${n})</button>`;
  box.querySelector<HTMLButtonElement>("#rest")!.onclick = async () => {
    const r = await invoke<{ ok: boolean; message: string }[]>("recycle_restore", { ids: [...binSel] });
    const ok = r.filter((x) => x.ok).length, bad = r.filter((x) => !x.ok);
    toast(`↩️ ${ok} rimessi al loro posto.` + (bad.length ? ` ${bad.length} non riusciti: ${bad[0].message}` : ""));
    binSel.clear(); showBin();
  };
  box.querySelector<HTMLButtonElement>("#purge")!.onclick = () => {
    box.innerHTML = `Eliminare per sempre ${n} ${n === 1 ? "elemento" : "elementi"}? <button class="btn danger" id="y">Sì</button> <button class="btn" id="no">No</button>`;
    box.querySelector<HTMLButtonElement>("#no")!.onclick = binActions;
    box.querySelector<HTMLButtonElement>("#y")!.onclick = async () => {
      const r = await invoke<{ ok: boolean; message: string }[]>("recycle_purge", { ids: [...binSel] });
      const freed = r.filter((x) => x.ok).reduce((a, x) => a + Number(x.message), 0);
      const bad = r.filter((x) => !x.ok);
      toast(`🔥 Liberati ${human(freed)}.` + (bad.length ? ` ${bad.length} non riusciti: ${bad[0].message}` : ""));
      binSel.clear(); showBin();
    };
  };
}
function catOf(name: string): string {
  const e = name.includes(".") ? name.split(".").pop()!.toLowerCase() : "";
  const m: Record<string, string[]> = {
    video: ["mp4", "mkv", "avi", "mov", "wmv", "webm"], image: ["jpg", "jpeg", "png", "gif", "webp", "heic", "bmp"],
    audio: ["mp3", "wav", "flac", "m4a", "ogg"], document: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt"],
    archive: ["zip", "rar", "7z", "iso"], app: ["exe", "msi", "dll"], temp: ["tmp", "log", "bak"],
  };
  return Object.keys(m).find((k) => m[k].includes(e)) ?? "other";
}

// ---------- Suggerimenti ----------
let suggRoot: string | null = null;
async function showSuggestions() {
  await refreshScans();
  if (!scans.length) {
    app.innerHTML = `<h2>Cosa posso eliminare?</h2><div class="sub">Prima apri un disco in <b>Esplora i dischi</b>: dopo l’analisi ti dico cosa conviene eliminare.</div>`;
    return;
  }
  if (!suggRoot || !scanFor(suggRoot)) suggRoot = scans[0].root;
  const picker = `<select id="root">${scans.map((s) => `<option ${s.root === suggRoot ? "selected" : ""}>${esc(s.root)}</option>`).join("")}</select>`;
  app.innerHTML = `<h2>Cosa posso eliminare?</h2><div class="sub">Cerco file grandi, vecchi e copie identiche… le copie richiedono qualche secondo.</div>${picker}<div class="loader indet"><div></div></div>`;
  let list: Suggestion[];
  try { list = await invoke<Suggestion[]>("suggestions", { root: suggRoot }); } catch (e) { toast(String(e)); return; }
  if (current !== "suggerimenti") return;
  // Bit ricorda cosa hai deciso di tenere: non lo ripropone
  const keptN = list.filter((x) => isKept(x.path)).length;
  list = list.filter((x) => !isKept(x.path));
  const groups = Object.keys(KINDS).map((k) => [k, list.filter((s) => s.kind === k)] as const).filter(([, v]) => v.length);
  const total = list.reduce((a, s) => a + s.size, 0);
  app.innerHTML = `<h2>Cosa posso eliminare?</h2><div class="sub">Niente viene eliminato senza conferma, e tutto va nel Cestino. Sistema e programmi sono esclusi.</div>
    <div class="toolbar">${picker}<span style="flex:1"></span><span id="trashbox"></span></div>
    <div class="hero"><div><div class="muted">Spazio che potresti recuperare</div><div class="bignum">${human(total)}</div>${keptN ? `<div class="muted">${keptN} ${keptN === 1 ? "file che tieni non è mostrato" : "file che tieni non sono mostrati"} <a href="#" id="unkeep">mostrali di nuovo</a></div>` : ""}</div></div>
    ${groups.length ? "" : "<p>Nessun suggerimento: il disco è in ordine 👍</p>"}
    ${groups.map(([k, v]) => `<h3>${KINDS[k]} · ${human(v.reduce((a, s) => a + s.size, 0))}</h3>
      <div class="list">${v.map((s) => `<label class="row">
        <input type="checkbox" data-path="${esc(s.path)}" ${selected.has(s.path) ? "checked" : ""}>
        <span style="font-size:20px">${cat(s.category).ic}</span>
        <div class="main"><div class="t">${esc(s.path)}</div><div class="muted">${esc(s.reason)} · modificato il ${date(s.modified)}</div></div>
        <div class="num">${human(s.size)}</div></label>`).join("")}</div>`).join("")}`;
  app.querySelector<HTMLSelectElement>("#root")!.onchange = (e) => { suggRoot = (e.target as HTMLSelectElement).value; showSuggestions(); };
  app.querySelectorAll<HTMLInputElement>("input[data-path]").forEach((cb) => {
    cb.onchange = () => { cb.checked ? selected.add(cb.dataset.path!) : selected.delete(cb.dataset.path!); if (cb.checked) botAdvise(cb.dataset.path!); renderTrashBox(showSuggestions); };
  });
  renderTrashBox(showSuggestions);
}


// ---------- Piano "Mi servono N GB" ----------
type VideoMove = { paths: string[]; folder: string; bytes: number; dest: string; dest_label: string; dest_free: number };
type OdCand = { path: string; on_disk: number; last_modified: number };
type PlanData = { onedrive: { root: string; folders: OdCand[] }[]; drive: Drive; is_admin: boolean; system_drive: boolean; recycle_bytes: number; caches: CacheReport[]; hidden: Hidden | null; hogs: Hog[]; videos: VideoMove | null; unused_programs: number; unused_programs_bytes: number };
type Step = { id: string; title: string; desc: string; bytes: number; level: "green" | "yellow" | "orange"; admin: boolean; viaBin: boolean; manual?: [string, () => void]; upTo?: boolean; run?: () => Promise<unknown> };
const LEVEL_COLOR: Record<string, string> = { green: "#4ade80", yellow: "#fbbf24", orange: "#fb923c" };
const GBN = 1e9;
let planTarget = Number(localStorage.getItem("pianoGB") || 50);
let planDrive: string | null = null;
let planData: PlanData | null = null;
let planChecked = new Set<string>();
let planTouched = false;

function planSteps(d: PlanData): Step[] {
  const steps: Step[] = [];
  if (d.recycle_bytes > 0) steps.push({ id: "bin", title: "Svuota il Cestino", desc: "File che hai già eliminato ma che occupano ancora spazio. Dopo non si possono più recuperare.", bytes: d.recycle_bytes, level: "green", admin: false, viaBin: false, run: () => invoke("empty_recycle_bin") });
  // le cache di programmi aperti non si possono pulire ora
  const safe = d.caches.filter((c) => c.safety === "safe" && !c.running);
  if (safe.length) {
    const apps = [...new Set(safe.map((c) => c.close_app).filter(Boolean))];
    steps.push({ id: "safe", title: "Cache e file temporanei", desc: `${safe.map((c) => c.name).join(", ")}. Si ricreano da soli.${apps.length ? ` Chiudi prima ${apps.join(", ")}.` : ""}`, bytes: safe.reduce((a, c) => a + c.size, 0), level: "green", admin: false, viaBin: false, run: () => invoke("clean_caches", { ids: safe.map((c) => c.id) }) });
  }
  const caution = d.caches.filter((c) => c.safety === "caution" && !c.running);
  if (caution.length) steps.push({ id: "caution", title: "Aggiornamenti scaricati e altre cache", desc: `${caution.map((c) => c.name).join(", ")}. Sicure, ma qualcosa andrà riscaricato.`, bytes: caution.reduce((a, c) => a + c.size, 0), level: "yellow", admin: caution.some((c) => c.needs_admin), viaBin: true, run: () => invoke("clean_caches", { ids: caution.map((c) => c.id) }) });
  for (const h of d.hogs) {
    const a = h.action;
    if (!a || a.opens_settings || !(h.freeable ?? 0)) continue;
    steps.push({ id: "hog-" + a.id, title: `${h.name}: ${a.label.toLowerCase()}`, desc: h.text, bytes: h.freeable ?? 0, level: "yellow", admin: a.needs_admin, viaBin: a.id === "clean_cbs" || a.id === "clean_nvidia", run: () => invoke("run_hog_action", { id: a.id }) });
  }
  if (d.hidden?.hibernate_bytes) {
    // Prima la scelta gentile: ridurre il file (l'avvio rapido resta). Spegnere solo se è già ridotto.
    if (!d.hidden.hibernate_reduced && d.hidden.ram_bytes && reduceSaving(d.hidden) > 0)
      steps.push({ id: "hreduce", title: "Riduci il file di ibernazione", desc: "L'avvio rapido continua a funzionare, sparisce solo «Iberna». Se ti serve ancora spazio puoi spegnerla del tutto in Pulisci.", bytes: reduceSaving(d.hidden), level: "yellow", admin: true, viaBin: false, run: () => invoke("reduce_hibernation") });
    else
      steps.push({ id: "hiber", title: "Spegni l'ibernazione", desc: "Toglie il file hiberfil.sys. Perdi «Iberna» e l'avvio rapido: il PC si accende qualche secondo più lentamente.", bytes: d.hidden.hibernate_bytes, level: "yellow", admin: true, viaBin: false, run: () => invoke("disable_hibernation") });
  }
  if (d.hidden && limitAbove(d.hidden) && limitSaving(d.hidden) > 0) steps.push({ id: "rlimit", title: `Limita i punti di ripristino al ${RESTORE_PCT}%`, desc: "Windows tiene i punti più recenti e cancella da solo i più vecchi che non ci stanno.", bytes: limitSaving(d.hidden), upTo: true, level: "yellow", admin: true, viaBin: false, run: () => invoke("limit_restore_space") });
  else if (d.hidden && (d.hidden.restore_points ?? 0) > 1 && (d.hidden.restore_bytes ?? 0) > 0) steps.push({ id: "restore", title: "Elimina i punti di ripristino vecchi", desc: `Tengo il più recente, tolgo gli altri ${(d.hidden.restore_points ?? 1) - 1}.`, bytes: d.hidden.restore_bytes ?? 0, upTo: true, level: "yellow", admin: true, viaBin: false, run: () => invoke("delete_old_restore_points") });
  // OneDrive: solo le cartelle non toccate da 2 mesi (quelle che usi restano scaricate)
  const old = d.onedrive.flatMap((o) => o.folders).filter((f) => f.last_modified && Date.now() / 1000 - f.last_modified > 60 * 86400);
  if (old.length) {
    const label = (p: string) => p.split(/[\\/]/).pop();
    steps.push({ id: "onedrive", title: `Lascia solo online ${old.length === 1 ? "1 cartella" : old.length + " cartelle"} di OneDrive`, desc: `${old.slice(0, 4).map((f) => label(f.path)).join(", ")}${old.length > 4 ? "…" : ""}: non le modifichi da almeno 2 mesi. Restano visibili e su OneDrive; si riscaricano quando le apri (serve internet). OneDrive libera lo spazio entro qualche minuto.`, bytes: old.reduce((a, f) => a + f.on_disk, 0), level: "yellow", admin: false, viaBin: false, run: () => invoke("onedrive_free", { paths: old.map((f) => f.path) }) });
  }
  if (d.videos) { const v = d.videos; steps.push({ id: "videos", title: `Sposta i Video su ${v.dest_label}`, desc: `I file della cartella Video vanno in ${v.dest}. Non perdi niente: cambiano solo posto.`, bytes: v.bytes, level: "orange", admin: false, viaBin: false, run: () => invoke("move_items", { paths: v.paths, dest: v.dest }) }); }
  if (d.unused_programs) steps.push({ id: "programs", title: `Disinstalla i programmi che non usi`, desc: `${d.unused_programs} programmi non usati da più di 6 mesi. Li scegli tu, uno per uno.`, bytes: d.unused_programs_bytes, level: "orange", admin: false, viaBin: false, manual: ["Apri Programmi", () => goTab("programmi", true)] });
  steps.push({ id: "files", title: "File grandi, vecchi e doppi", desc: "Ti mostro i file più pesanti del disco: decidi tu cosa eliminare.", bytes: 0, level: "orange", admin: false, viaBin: false, manual: ["Cosa posso eliminare?", () => goTab("suggerimenti", true)] });
  return steps;
}

const usable = (s: Step, admin: boolean) => !s.manual && (!s.admin || admin) && s.bytes > 0;
function planSum(steps: Step[], checked: Set<string>): number {
  const bin = checked.has("bin");
  return steps.filter((s) => checked.has(s.id) && !s.manual).reduce((a, s) => a + (s.viaBin && !bin ? 0 : s.bytes), 0);
}
/** Sceglie i passi più sicuri, nell'ordine, finché basta. Mai spostare file personali in automatico. */
function planAutoSelect(steps: Step[], need: number, admin: boolean): Set<string> {
  const sel = new Set<string>();
  for (const s of steps) {
    if (planSum(steps, sel) >= need) break;
    if (s.level === "orange" || !usable(s, admin)) continue;
    if (s.viaBin && !sel.has("bin") && steps.some((x) => x.id === "bin")) sel.add("bin");
    sel.add(s.id);
  }
  return sel;
}

async function showPlan(reload = false) {
  if (!drives.length) drives = await invoke<Drive[]>("list_drives");
  const fixed = drives.filter((d) => d.kind === "fixed" || d.kind === "removable");
  if (!planDrive || !fixed.some((d) => d.path === planDrive)) planDrive = (fixed.find((d) => /^c:/i.test(d.path)) ?? fixed[0])?.path ?? null;
  if (!planDrive) { app.innerHTML = `<h2>🎯 Fai spazio</h2><div class="sub">Nessun disco trovato.</div>`; return; }
  const head = `<h2>🎯 Fai spazio</h2><div class="sub">Dimmi quanto spazio ti serve: preparo un piano che parte dalle cose più sicure. Niente viene fatto senza il tuo via.</div>`;
  if (!planData || reload || planData.drive.path !== planDrive) {
    app.innerHTML = `${head}<div class="scanbox"><div class="bignum">Preparo il piano…</div><div class="loader indet"><div></div></div><div class="muted">Misuro Cestino, cache, sprechi di Windows e cartelle. Non tocco niente.</div></div>`;
    try { planData = await invoke<PlanData>("plan_data", { drive: planDrive }); } catch (e) { toast(String(e)); return; }
    if (current !== "piano") return;
    planTouched = false;
  }
  renderPlan();
}

function renderPlan() {
  const d = planData!;
  const steps = planSteps(d);
  const free = d.drive.free;
  const target = planTarget * GBN;
  const need = Math.max(0, target - free);
  if (!planTouched) planChecked = planAutoSelect(steps, need, d.is_admin);
  const sum = planSum(steps, planChecked);
  const reachable = planSum(steps, new Set(steps.filter((s) => usable(s, d.is_admin)).map((s) => s.id)));
  const pct = need ? Math.min(100, (sum / need) * 100) : 100;
  const fixed = drives.filter((x) => x.kind === "fixed" || x.kind === "removable");
  const name = d.drive.path.replace(/\\$/, "");
  let msg: string;
  if (!need) msg = `🎉 Su ${name} hai già ${human(free)} liberi: bastano per ${planTarget} GB.`;
  else if (sum >= need) msg = `✅ Con questi passi su ${name} avrai circa ${human(free + sum)} liberi: obiettivo raggiunto.`;
  else {
    const missing = need - sum;
    const orange = steps.filter((s) => s.level === "orange" && usable(s, d.is_admin) && !planChecked.has(s.id));
    const adminSteps = steps.filter((s) => s.admin && !d.is_admin && s.bytes > 0);
    const parts = [`Mancano ${human(missing)}.`];
    if (orange.length) parts.push(`Con «${orange[0].title}» si arriva a ${human(free + sum + orange[0].bytes)} liberi.`);
    if (adminSteps.length) parts.push(`Aprendo SpazioLibero come amministratore si aggiungono fino a ${human(adminSteps.reduce((a, s) => a + s.bytes, 0))}.`);
    if (reachable < need && !orange.length) parts.push("Poi guarda i programmi che non usi e i file più grandi qui sotto.");
    msg = parts.join(" ");
  }
  app.innerHTML = `<h2>🎯 Fai spazio</h2><div class="sub">Dimmi quanto spazio ti serve: preparo un piano che parte dalle cose più sicure. Niente viene fatto senza il tuo via.</div>
    <div class="hero plan-hero">
      <div class="plan-q"><div class="muted">Quanto spazio libero ti serve?</div>
        <div class="plan-input"><input type="number" id="gb" min="1" max="5000" value="${planTarget}"><span>GB su</span>
          <select id="pdisk">${fixed.map((x) => `<option value="${esc(x.path)}" ${x.path === d.drive.path ? "selected" : ""}>${esc(x.path.replace(/\\$/, ""))} ${esc(x.label || "")} · ${human(x.free)} liberi</option>`).join("")}</select></div>
        <div class="plan-presets"><button class="chip" data-gb="80">🎮 Per un gioco · 80 GB</button><button class="chip" data-gb="30">🪟 Per un aggiornamento di Windows · 30 GB</button><button class="chip" data-gb="50">📱 Per le foto del telefono · 50 GB</button></div>
      </div>
      <div class="plan-goal"><div class="muted">${need ? `Ora hai ${human(free)} liberi: devo liberarne ${human(need)}` : "Obiettivo già raggiunto"}</div>
        <div class="bignum">${need ? `${human(Math.min(sum, need))} <span class="muted" style="font-size:16px">di ${human(need)}</span>` : "🎉"}</div>
        <div class="loader plan-bar ${sum >= need ? "done" : ""}"><div style="width:${pct}%"></div></div></div>
    </div>
    <div class="plan-msg">${msg}</div>
    <div class="muted" style="margin:4px 0 10px"><span class="dot safe" style="display:inline-block"></span> sicuro &nbsp; <span class="dot caution" style="display:inline-block"></span> sicuro, con un effetto da sapere &nbsp; <span class="dot" style="display:inline-block;background:${LEVEL_COLOR.orange}"></span> tocca i tuoi file o programmi: lo scegli tu</div>
    <div class="list">${steps.map((s, i) => {
      const can = usable(s, d.is_admin);
      const binOff = s.viaBin && !planChecked.has("bin");
      return `<label class="row plan-step ${planChecked.has(s.id) ? "on" : ""} ${can || s.manual ? "" : "off"}">
        ${s.manual ? `<span class="plan-n">${i + 1}</span>` : `<input type="checkbox" data-step="${s.id}" ${planChecked.has(s.id) ? "checked" : ""} ${can ? "" : "disabled"}>`}
        <span class="dot" style="background:${LEVEL_COLOR[s.level]}"></span>
        <div class="main"><div class="t">${esc(s.title)}</div><div class="muted">${esc(s.desc)}${s.viaBin ? ` Va nel Cestino: lo spazio si libera ${binOff ? "solo se svuoti anche il Cestino" : "quando il piano svuota il Cestino, alla fine"}.` : ""}${s.admin && !d.is_admin ? ` <a href="#" class="adm">Serve l'amministratore</a>.` : ""}</div></div>
        <div class="num">${s.bytes ? (s.upTo ? "fino a " : "") + human(s.bytes) : ""}${s.manual ? `<button class="btn" data-manual="${s.id}">${esc(s.manual[0])}</button>` : ""}</div></label>`;
    }).join("")}</div>
    <div class="toolbar plan-go"><button class="btn primary big" id="go" ${sum ? "" : "disabled"}>🚀 Libera ${human(sum)}</button><button class="btn" id="re">↻ Ricalcola</button>${concrete(sum) ? `<span class="muted">= ${concrete(sum)}</span>` : ""}
      <span class="muted">Prima di partire ti chiedo conferma.</span></div>`;

  const gb = app.querySelector<HTMLInputElement>("#gb")!;
  gb.onchange = () => { planTarget = Math.max(1, Math.min(5000, Number(gb.value) || 50)); localStorage.setItem("pianoGB", String(planTarget)); planTouched = false; renderPlan(); };
  app.querySelectorAll<HTMLButtonElement>(".chip").forEach((b) => (b.onclick = () => { planTarget = Number(b.dataset.gb); localStorage.setItem("pianoGB", String(planTarget)); planTouched = false; renderPlan(); }));
  app.querySelector<HTMLSelectElement>("#pdisk")!.onchange = (e) => { planDrive = (e.target as HTMLSelectElement).value; showPlan(); };
  app.querySelectorAll<HTMLInputElement>("input[data-step]").forEach((cb) => (cb.onchange = () => { planTouched = true; cb.checked ? planChecked.add(cb.dataset.step!) : planChecked.delete(cb.dataset.step!); renderPlan(); }));
  app.querySelectorAll<HTMLButtonElement>("[data-manual]").forEach((b) => (b.onclick = (e) => { e.preventDefault(); steps.find((s) => s.id === b.dataset.manual)!.manual![1](); }));
  app.querySelectorAll<HTMLElement>(".adm").forEach((a) => (a.onclick = (e) => { e.preventDefault(); invoke("relaunch_as_admin").catch((x) => toast(String(x))); }));
  app.querySelector<HTMLButtonElement>("#re")!.onclick = () => showPlan(true);
  app.querySelector<HTMLButtonElement>("#go")!.onclick = () => confirmPlan(steps.filter((s) => planChecked.has(s.id) && s.run), sum);
}

function confirmPlan(chosen: Step[], sum: number) {
  const box = app.querySelector<HTMLElement>(".plan-go")!;
  box.innerHTML = `<div class="plan-confirm"><b>Faccio questi ${chosen.length} passi?</b><ol>${chosen.map((s) => `<li>${esc(s.title)}${s.bytes ? ` · ${human(s.bytes)}` : ""}</li>`).join("")}</ol>
    <div><button class="btn danger" id="yes">Sì, libera ${human(sum)}</button> <button class="btn" id="no">No</button></div></div>`;
  box.querySelector<HTMLButtonElement>("#no")!.onclick = renderPlan;
  box.querySelector<HTMLButtonElement>("#yes")!.onclick = () => runPlan(chosen);
}

async function runPlan(chosen: Step[]) {
  const d = planData!;
  // il Cestino per ultimo: così si libera anche quello che i passi ci hanno messo
  const order = [...chosen.filter((s) => s.id !== "bin"), ...chosen.filter((s) => s.id === "bin")];
  const before = (await invoke<Drive[]>("list_drives")).find((x) => x.path === d.drive.path)?.free ?? d.drive.free;
  const overlay = document.createElement("div");
  overlay.className = "overlay";
  const draw = (state: Record<string, string>, done = false, extra = "") => {
    overlay.innerHTML = `<div class="scanbox plan-run"><div class="bignum">${done ? "Fatto!" : "Libero spazio…"}</div>
      ${done ? "" : `<div class="loader indet"><div></div></div>`}
      <div class="list">${order.map((s) => `<div class="row"><span style="width:22px">${state[s.id] ?? "○"}</span><div class="main"><div class="t">${esc(s.title)}</div></div></div>`).join("")}</div>${extra}</div>`;
  };
  const state: Record<string, string> = {};
  draw(state);
  document.body.appendChild(overlay);
  const errors: string[] = [];
  for (const s of order) {
    state[s.id] = "⏳"; draw(state);
    try {
      const r: any = await s.run!();
      const bad = Array.isArray(r) ? r.filter((x) => x && x.ok === false) : [];
      state[s.id] = bad.length ? "⚠️" : "✅";
      if (bad.length) errors.push(`${s.title}: ${bad.length} elementi non riusciti (${bad[0].message})`);
    } catch (e) { state[s.id] = "❌"; errors.push(`${s.title}: ${e}`); }
    draw(state);
  }
  const after = (await invoke<Drive[]>("list_drives")).find((x) => x.path === d.drive.path)?.free ?? before;
  const freed = Math.max(0, after - before);
  const ok = after >= planTarget * GBN;
  draw(state, true, `<div class="plan-result">${ok ? "🎉" : "👍"} Liberati <b>${human(freed)}</b>. Ora su ${esc(d.drive.path.replace(/\\$/, ""))} hai <b>${human(after)}</b> liberi${ok ? `: bastano per ${planTarget} GB.` : "."}
    ${errors.length ? `<div class="muted" style="margin-top:8px">${errors.map(esc).join("<br>")}</div>` : ""}</div>
    <button class="btn primary" id="close">Chiudi</button>`);
  overlay.querySelector<HTMLButtonElement>("#close")!.onclick = () => { overlay.remove(); showPlan(true); };
  await refreshScans();
}

// ---------- sezioni ----------
function showDischi() {
  // Tornando alla sezione si ritrova la pagina dov'eri.
  if (view.kind === "scan" && scanning) return showScan();
  if (view.kind === "dir") return showDir(view.dir, false);
  if (view.kind === "search") return showSearch(view.dir, view.query, view.title);
  showHome();

}
const views: Record<string, () => void> = { panoramica: showOverview, piano: () => showPlan(), dischi: showDischi, pulizia: showCleaner, programmi: () => showPrograms(), giochi: () => showGames(), foto: () => showPhotos(), archivio: () => showArchive(), impostazioni: showSettings, cestino: showBin, suggerimenti: showSuggestions };
const SIMPLE_TABS = ["panoramica", "piano", "cestino", "impostazioni"];
function goTab(tab: string, render = false) {
  if (tab !== current) { selected.clear(); photoPreselect = true; }
  if (!SIMPLE_TABS.includes(tab)) setShowAll(true);
  current = tab;
  document.querySelectorAll<HTMLElement>("aside button[data-tab]").forEach((x) => x.classList.toggle("active", x.dataset.tab === tab));
  if (render) views[tab]();
  if (botOpen) botRender();
}
document.querySelectorAll<HTMLButtonElement>("aside button[data-tab]").forEach((b) => {
  b.onclick = () => goTab(b.dataset.tab!, true);
});
// ---------- Modalità semplice (idea 14) ----------
function setShowAll(on: boolean) {
  document.body.classList.toggle("showall", on);
  const more = document.querySelector<HTMLElement>("#more");
  if (more) more.innerHTML = on ? `<span class="ico">➖</span><span class="lbl">Meno funzioni</span>` : `<span class="ico">➕</span><span class="lbl">Altre funzioni</span>`;
}
function setSimple(on: boolean) {
  localStorage.setItem("modoSemplice", on ? "1" : "0");
  document.body.classList.toggle("simple", on);
  setShowAll(false);
}
setSimple(localStorage.getItem("modoSemplice") === "1");
document.querySelector<HTMLButtonElement>("#more")!.onclick = () => setShowAll(!document.body.classList.contains("showall"));

// ---------- Prima apertura: benvenuto in tre passi ----------
async function showWelcome() {
  const ds = (await invoke<Drive[]>("list_drives")).filter((d) => d.kind !== "cdrom");
  const st = await invoke<Settings>("get_settings");
  const overlay = document.createElement("div");
  overlay.className = "overlay";
  document.body.appendChild(overlay);
  let step = 0, worry = "full", simple = true, auto = true;
  const done = async (skip: boolean) => {
    localStorage.setItem("benvenutoFatto", "1");
    overlay.remove();
    if (skip) return;
    setSimple(simple);
    try { await invoke("set_settings", { settings: { ...st, auto_clean: auto } }); } catch (e) { toast(String(e)); }
    if (worry === "full") goTab("piano", true);
    else if (worry === "order") goTab("dischi", true);
    else goTab("panoramica", true);
    toast(auto ? "✓ Pronto! Pulirò da solo i file inutili ogni settimana." : "✓ Pronto!");
  };
  const choice = (group: string, val: string, on: boolean, big: string, title: string, desc: string) =>
    `<button class="choice ${on ? "on" : ""}" data-g="${group}" data-v="${val}"><span class="big">${big}</span><span><b>${title}</b><span class="muted">${desc}</span></span></button>`;
  const render = () => {
    const bar = `<div class="steps">${[0, 1, 2].map((i) => `<i class="${i <= step ? "on" : ""}"></i>`).join("")}</div>`;
    let body = "";
    if (step === 0) {
      body = `<h3>👋 Ciao, sono SpazioLibero</h3><div class="muted">Ti aiuto a capire cosa riempie il computer e a liberare spazio senza rischi. Ecco i dischi che ho trovato:</div>
        <div style="margin:12px 0">${ds.map((d) => { const p = d.total ? ((d.total - d.free) / d.total) * 100 : 0; return `<div class="wdrive"><span style="font-size:24px">${d.kind === "removable" ? "🔌" : d.kind === "network" ? "🌐" : "💽"}</span>
          <div style="flex:1"><b>${esc(d.label || "Disco locale")} (${esc(d.path.replace(/\\$/, ""))})</b> <span class="muted">${mediaLabel(d)}</span>
          <div class="usage ${p > 90 ? "full" : ""}" style="margin-top:6px"><div style="width:${p}%"></div></div></div>
          <div class="num" style="text-align:right"><b>${human(d.free)}</b><div class="muted">liberi</div></div></div>`; }).join("")}</div>
        <div class="muted">Non cancello mai niente senza chiedertelo, e quasi tutto va nel Cestino.</div>`;
    } else if (step === 1) {
      body = `<h3>Cosa ti preoccupa?</h3><div class="choices">
          ${choice("w", "full", worry === "full", "🎯", "Il disco è pieno", "Ti preparo un piano per liberare i GB che ti servono.")}
          ${choice("w", "order", worry === "order", "🗂️", "Voglio fare ordine", "Ti mostro cosa occupa spazio, cartella per cartella.")}
          ${choice("w", "clean", worry === "clean", "✨", "Solo tenerlo pulito", "Controllo io ogni tanto e ti avviso.")}</div>
        <h3 style="font-size:17px">Quante funzioni vuoi vedere?</h3><div class="choices">
          ${choice("m", "simple", simple, "🙂", "Solo l'essenziale", "Panoramica, Fai spazio e Cestino. Il resto è a un clic con «Altre funzioni».")}
          ${choice("m", "all", !simple, "🧰", "Tutto", "Esplora, programmi, giochi, foto doppie e il resto.")}</div>`;
    } else {
      body = `<h3>Pulizia automatica?</h3><div class="muted">Una volta alla settimana tolgo da solo i file temporanei sicuri, anche a programma chiuso. Ti avviso anche se un disco si sta riempiendo.</div>
        <div class="choices">${choice("a", "yes", auto, "🧹", "Sì, pensaci tu", "Solo le voci sicure, senza chiudere programmi.")}
          ${choice("a", "no", !auto, "✋", "No, faccio io", "Puoi accenderla quando vuoi in Impostazioni.")}</div>`;
    }
    overlay.innerHTML = `<div class="scanbox welcome">${bar}${body}
      <div class="actions" style="margin-top:16px;justify-content:space-between">
        <button class="btn" id="skip">${step ? "← Indietro" : "Salta"}</button>
        <button class="btn primary" id="next">${step < 2 ? "Avanti →" : "Inizia 🚀"}</button></div></div>`;
    overlay.querySelectorAll<HTMLButtonElement>(".choice").forEach((b) => (b.onclick = () => {
      const v = b.dataset.v!;
      if (b.dataset.g === "w") worry = v; else if (b.dataset.g === "m") simple = v === "simple"; else auto = v === "yes";
      render();
    }));
    overlay.querySelector<HTMLButtonElement>("#skip")!.onclick = () => (step ? (step--, render()) : done(true));
    overlay.querySelector<HTMLButtonElement>("#next")!.onclick = () => (step < 2 ? (step++, render()) : done(false));
  };
  render();
}

// ---------- Icona vicino all'orologio e tasto destro "Analizza" (idea 16) ----------
function analyze(path: string) {
  goTab("dischi");
  openDrive(path);
}
listen<string>("analizza", (e) => analyze(e.payload));
listen<string>("vai", (e) => goTab(e.payload, true));

showOverview();
invoke<string | null>("take_start_path").then((p) => {
  if (p) analyze(p);
  else if (localStorage.getItem("benvenutoFatto") !== "1") showWelcome();
}).catch(() => { if (localStorage.getItem("benvenutoFatto") !== "1") showWelcome(); });

// ---------- aggiornamenti ----------
type UpdateInfo = { current: string; latest: string; available: boolean; notes: string; url: string | null; size: number; checksum_url: string | null };
async function checkUpdate(manual: boolean) {
  const box = document.querySelector<HTMLElement>("#update")!;
  const ver = document.querySelector<HTMLElement>("#version")!;
  try {
    const u = await invoke<UpdateInfo>("check_update");
    ver.innerHTML = `versione ${esc(u.current)} · <a href="#" id="chk" style="color:var(--muted)">controlla</a>`;
    ver.querySelector<HTMLElement>("#chk")!.onclick = (e) => { e.preventDefault(); checkUpdate(true); };
    if (!u.available || !u.url) { box.innerHTML = ""; if (manual) toast("✓ Hai già l'ultima versione"); return; }
    box.innerHTML = `<button class="upd" title="Aggiorna alla ${esc(u.latest)}\n${esc(u.notes)}"><span class="ico">⬆️</span><span class="lbl">Aggiorna alla ${esc(u.latest)}</span><span class="dotnew"></span></button>`;
    const b = box.querySelector<HTMLButtonElement>("button")!;
    b.onclick = async () => {
      b.disabled = true; b.innerHTML = `<span class="ico">⏳</span><span class="lbl">Scarico ${human(u.size)}…</span>`;
      try { await invoke("install_update", { url: u.url, checksumUrl: u.checksum_url }); }
      catch (e) { toast(String(e)); b.disabled = false; b.innerHTML = `<span class="ico">⬆️</span><span class="lbl">Aggiorna alla ${esc(u.latest)}</span>`; }
    };
  } catch (e) {
    if (manual) toast(String(e));
  }
}
checkUpdate(false);
// Ricontrolla da solo ogni 30 minuti e quando torni sulla finestra.
setInterval(() => checkUpdate(false), 30 * 60 * 1000);
let lastFocusCheck = Date.now();
window.addEventListener("focus", () => { if (Date.now() - lastFocusCheck > 5 * 60 * 1000) { lastFocusCheck = Date.now(); checkUpdate(false); } });

// Menu laterale riducibile (la scelta resta salvata)
if (localStorage.getItem("menuRidotto") === "1") document.body.classList.add("collapsed");
document.querySelectorAll<HTMLElement>("aside button[data-tab]").forEach((b) => (b.title = b.querySelector(".lbl")?.textContent ?? ""));
document.querySelector<HTMLButtonElement>("#collapse")!.onclick = () => {
  const c = document.body.classList.toggle("collapsed");
  localStorage.setItem("menuRidotto", c ? "1" : "0");
};

document.addEventListener("click", (e) => {
  const a = (e.target as HTMLElement).closest("#unkeep");
  if (!a) return;
  e.preventDefault();
  localStorage.setItem("bitTenuti", "[]");
  toast("Ok, ti mostro di nuovo tutto.");
  showSuggestions();
});

// ---------- Mini assistente: Bit, il robottino ----------
type Tip = { text: string; action?: [string, () => void]; id?: string; extra?: [string, () => void] };

// ---------- Bit impara dalle tue scelte (idea 19), tutto sul PC ----------
/** Consigli ignorati: id -> fino a quando (0 = per sempre). */
function bitIgnored(): Record<string, number> { return JSON.parse(localStorage.getItem("bitIgnora") ?? "{}"); }
function bitIgnore(id: string, days: number | null) {
  const m = bitIgnored();
  m[id] = days === null ? 0 : Date.now() / 1000 + days * DAY;
  localStorage.setItem("bitIgnora", JSON.stringify(m));
}
function bitHidden(id?: string): boolean {
  if (!id) return false;
  const v = bitIgnored()[id];
  return v !== undefined && (v === 0 || v > Date.now() / 1000);
}
/** File e cartelle che hai deciso di tenere: Bit non te li ripropone. */
function bitKept(): string[] { return JSON.parse(localStorage.getItem("bitTenuti") ?? "[]"); }
function bitKeep(path: string, on: boolean) {
  const k = bitKept().filter((p) => norm(p) !== norm(path));
  if (on) k.push(path);
  localStorage.setItem("bitTenuti", JSON.stringify(k.slice(-500)));
}
const isKept = (path: string) => bitKept().some((p) => norm(p) === norm(path));
const BOT_SVG = `<svg viewBox="0 0 80 88" width="76" height="84" aria-hidden="true">
  <defs><linearGradient id="botg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#7dd3fc"/><stop offset="1" stop-color="#a78bfa"/></linearGradient></defs>
  <line x1="40" y1="14" x2="40" y2="4" stroke="#7dd3fc" stroke-width="3" stroke-linecap="round"/>
  <circle class="bot-ant" cx="40" cy="4" r="4" fill="#fbbf24"/>
  <rect x="8" y="14" width="64" height="50" rx="20" fill="url(#botg)"/>
  <rect x="16" y="24" width="48" height="30" rx="14" fill="#0b1020"/>
  <g class="bot-eyes"><ellipse cx="31" cy="38" rx="5" ry="6" fill="#7dd3fc"/><ellipse cx="49" cy="38" rx="5" ry="6" fill="#7dd3fc"/></g>
  <path d="M34 47 Q40 51 46 47" stroke="#7dd3fc" stroke-width="2.5" fill="none" stroke-linecap="round"/>
  <circle cx="12" cy="44" r="5" fill="#a78bfa"/><circle cx="68" cy="44" r="5" fill="#a78bfa"/>
  <rect x="26" y="66" width="28" height="14" rx="7" fill="url(#botg)"/>
  <circle cx="40" cy="73" r="3" fill="#0b1020"/>
</svg>`;
const SECTION_TIPS: Record<string, string> = {
  piano: "Scrivi quanti GB ti servono: scelgo io i passi più sicuri. Quelli <span style='color:#fb923c'>arancioni</span> toccano i tuoi file, quindi li decidi tu.",
  panoramica: "Ciao, sono <b>Bit</b>! 👋 Qui vedi quanto sono pieni i tuoi dischi. Cliccane uno per scoprire cosa c'è dentro.",
  dischi: "Clicca una cartella per entrarci. Spunta un file e ti dico se si può eliminare, oppure spostalo su un altro disco.",
  pulizia: "Le voci con il pallino <span style='color:#4ade80'>verde</span> sono sicure: puoi pulirle senza pensarci.",
  programmi: "I programmi in giallo non li usi da più di 6 mesi: sono i primi candidati da disinstallare.",
  giochi: "I giochi in giallo non li apri da più di 3 mesi. Se sono sull'SSD, spostali sul disco meccanico dal launcher: si riscaricano solo se li disinstalli.",
  foto: "Ho già selezionato le copie peggiori: quella con ⭐ resta. Controlla le anteprime e premi «Sposta nel Cestino».",
  suggerimenti: "Questi file sono grandi, vecchi o doppi. Spunta quelli che non ti servono: finiscono nel Cestino, quindi puoi sempre recuperarli.",
  cestino: "Nel Cestino i file occupano ancora spazio! Se sei sicuro, eliminali per sempre. Se hai sbagliato, «Rimetti a posto». Quello con ♻️ l'ho messo io: si svuota da solo dopo 7 giorni.",
  impostazioni: "Attiva la pulizia automatica e ci penso io, anche con il programma chiuso. 🤖",
};
let botTips: Tip[] = [];
let botOpen = false;
let botSeen = new Set<string>();

function botRender(extra?: Tip) {
  const el = document.querySelector<HTMLElement>("#bot")!;
  const live = botTips.filter((t) => !bitHidden(t.id));
  const tips: Tip[] = extra ? [extra] : [{ text: SECTION_TIPS[current] ?? SECTION_TIPS.panoramica }, ...live];
  const hasNews = live.some((t) => !botSeen.has(t.text));
  el.innerHTML = `${botOpen ? `<div class="bot-bubble">
      <button class="bot-x" title="Chiudi">✕</button>
      ${tips.map((t, i) => `<div class="bot-tip">${t.text}<div class="bot-acts">${t.action ? `<button class="btn primary bot-act" data-i="${i}">${t.action[0]}</button>` : ""}${t.extra ? `<button class="btn bot-extra" data-i="${i}">${t.extra[0]}</button>` : ""}
        ${t.id ? `<button class="bot-later" data-i="${i}" data-days="7">Non ora</button><button class="bot-later" data-i="${i}">Non chiedermelo più</button>` : ""}</div></div>`).join("")}
    </div>` : ""}
    <button class="bot-body" title="Bit, il tuo assistente">${BOT_SVG}${!botOpen && hasNews ? `<span class="bot-badge">${live.length}</span>` : ""}</button>`;
  el.querySelector<HTMLButtonElement>(".bot-body")!.onclick = () => { botOpen = !botOpen; if (botOpen) botTips.forEach((t) => botSeen.add(t.text)); botRender(); };
  el.querySelector<HTMLButtonElement>(".bot-x")?.addEventListener("click", () => { botOpen = false; botRender(); });
  el.querySelectorAll<HTMLButtonElement>(".bot-act").forEach((b) => (b.onclick = () => { tips[Number(b.dataset.i)].action![1](); botOpen = false; botRender(); }));
  el.querySelectorAll<HTMLButtonElement>(".bot-extra").forEach((b) => (b.onclick = () => { tips[Number(b.dataset.i)].extra![1](); }));
  el.querySelectorAll<HTMLButtonElement>(".bot-later").forEach((b) => (b.onclick = () => {
    const t = tips[Number(b.dataset.i)];
    bitIgnore(t.id!, b.dataset.days ? Number(b.dataset.days) : null);
    toast(b.dataset.days ? "Ok, te lo ricordo tra una settimana." : "Ok, non te lo dico più.");
    botRender();
  }));
}

/** Bit dice qualcosa subito (es. il consiglio su un file selezionato). */
function botSay(text: string, action?: [string, () => void], extra?: [string, () => void]) {
  botOpen = true;
  botRender({ text, action, extra });
}

/** Consiglio dell'esperto offline sull'ultimo elemento selezionato. */
async function botAdvise(path: string) {
  const [a] = await invoke<{ verdict: string; text: string }[]>("advise", { paths: [path] });
  if (!a) return;
  const face: Record<string, string> = { safe: "✅ Puoi eliminarlo.", caution: "🤔 Puoi, ma controlla.", keep: "⛔ Meglio non toccarlo.", unknown: "❓ Non lo conosco." };
  const name = path.split(/[\\/]/).filter(Boolean).pop() ?? path;
  if (isKept(path)) {
    botSay(`<b>${esc(name)}</b><br>✋ Avevi deciso di tenerlo: non te lo propongo tra le cose da eliminare.`, undefined,
      ["Ho cambiato idea", () => { bitKeep(path, false); toast("Ok, lo dimentico."); botAdvise(path); }]);
    return;
  }
  botSay(`<b>${esc(name)}</b><br>${face[a.verdict] ?? ""} ${esc(a.text)}`, undefined,
    ["✋ Lo tengo", () => { bitKeep(path, true); selected.delete(path); toast(`Ricordo che «${name}» lo tieni.`); botOpen = false; renderTrashBox(() => { if (view.kind === "dir") showDir(view.dir, false); }); botRender(); }]);
}

/** Raccoglie i consigli importanti (dischi pieni, cache, Cestino...). */
async function botCollect() {
  const tips: Tip[] = [];
  try {
    const ds = await invoke<Drive[]>("list_drives");
    for (const d of ds) {
      const p = d.total ? ((d.total - d.free) / d.total) * 100 : 0;
      if (p >= 90) tips.push({ id: `pieno-${d.path}`, text: `⚠️ Il disco <b>${esc(d.path.replace(/\\$/, ""))}</b> è pieno al ${p.toFixed(0)}%. Vediamo cosa occupa spazio?`, action: ["Esplora", () => { goTab("dischi"); openDrive(d.path); }] });
    }
    const fcs = await invoke<Forecast[]>("forecasts").catch(() => [] as Forecast[]);
    const week = await invoke<string[]>("weekly_summary").catch(() => [] as string[]);
    if (week.length) tips.push({ id: `settimana-${Math.floor(Date.now() / 1000 / (7 * DAY))}`, text: `📅 <b>Questa settimana</b>: ${week.map(esc).join("; ")}.`, action: ["Vediamo", () => goTab("panoramica", true)] });
    for (const f of fcs) if (f.days_left !== null && f.days_left <= 30) tips.push({ id: `previsione-${f.drive}`, text: `📈 Il disco <b>${esc(f.drive.replace(/\\$/, ""))}</b> si riempie di circa ${human(f.per_day)} al giorno: a questo ritmo è pieno ${whenText(f.days_left)}.`, action: ["Fai spazio", () => goTab("piano", true)] });
    const h = await invoke<{ is_admin: boolean; recycle_bytes: number; hibernate_bytes: number }>("hidden_space");
    if (h.recycle_bytes > 500e6) tips.push({ id: "cestino", text: `🗑️ Nel Cestino ci sono ancora <b>${human(h.recycle_bytes)}</b>.`, action: ["Apri il Cestino", () => goTab("cestino", true)] });
    const c = await invoke<{ size: number; safety: string; found: boolean }[]>("cache_report");
    const safe = c.filter((r) => r.found && r.safety === "safe").reduce((a, r) => a + r.size, 0);
    if (safe > 300e6) tips.push({ id: "cache", text: `🧹 Ho trovato <b>${human(safe)}</b> di file inutili che si possono pulire senza rischi.`, action: ["Pulisci", () => goTab("pulizia", true)] });
    const st = await invoke<{ auto_clean: boolean }>("get_settings");
    if (!st.auto_clean) tips.push({ id: "auto", text: "💡 Lo sapevi? Posso pulire da solo ogni settimana.", action: ["Attiva", () => goTab("impostazioni", true)] });
    // i "mangia-spazio" di Windows con qualcosa da liberare
    const hogs = await invoke<Hog[]>("windows_hogs").catch(() => [] as Hog[]);
    hogsCache ??= hogs;
    for (const g of hogs.filter((x) => (x.level === "warn" || x.level === "bad") && (x.freeable ?? 0) > 1e9).slice(0, 2))
      tips.push({ id: `hog-${g.id}`, text: `🐘 <b>${esc(g.name)}</b>: si possono liberare circa ${human(g.freeable ?? 0)}.`, action: ["Vediamo", () => goTab("pulizia", true)] });
  } catch { /* consigli facoltativi */ }
  botTips = tips;
  botRender();
}
botRender();
setTimeout(botCollect, 1500);
