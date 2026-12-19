import { invoke } from "@tauri-apps/api/core";
import type { CsDiff, CsDiffEntry, CsPing, SyncProgress } from "./types";
import { humanSize, loaderMatches } from "./util";

export interface InstallerDeps {
  getInstanceDir: () => string;
  isInstalling: () => boolean;
  setInstalling: (value: boolean) => void;
  onInstalledToInstance: () => Promise<void>;
  goHome: () => void;
}

const INST_TARGET_MC = "26.1.2";
const INST_TARGET_LOADER = "fabric";
const INST_TARGET_LOADER_VERSION = "0.20.1";
const DEFAULT_ADDRESS = "modpack.errnicraft.ru";

let deps: InstallerDeps;
let instAddress = DEFAULT_ADDRESS;
let instHost = "";
let instConnected = false;
let instConnecting = false;
let instDiff: CsDiffEntry[] = [];
let instFree = 0;
let instExcluded = new Set<string>();
let instForever = new Set<string>();
let instCollapsed = new Set<string>();
let instCtxEntry: CsDiffEntry | null = null;

const checkSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>`;
const crossSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round"><path d="M18 6 6 18M6 6l12 12"/></svg>`;
const minusSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round"><path d="M5 12h14"/></svg>`;
const chevSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>`;
const folderSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/></svg>`;
const cubeSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73z"/><path d="M12 22V12"/><path d="m3.3 7 7.703 4.734a2 2 0 0 0 1.994 0L20.7 7"/><path d="m7.5 4.27 9 5.15"/></svg>`;
const fileIconSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/></svg>`;

function setText(el: Element | null, text: string) {
  if (el) el.textContent = text;
}

function showInstScreen(name: "address" | "sync" | "progress" | "mismatch") {
  for (const [id, screen] of [
    ["#inst-screen-address", "address"],
    ["#inst-screen-sync", "sync"],
    ["#inst-screen-progress", "progress"],
    ["#inst-screen-mismatch", "mismatch"],
  ] as const) {
    const el = document.querySelector<HTMLElement>(id);
    if (el) el.hidden = screen !== name;
  }
}

function appendInstLog(text: string) {
  const log = document.querySelector<HTMLElement>("#inst-log");
  if (!log || !text) return;
  const line = document.createElement("div");
  line.textContent = text;
  log.appendChild(line);
  while (log.children.length > 40) log.firstElementChild?.remove();
  log.scrollTop = log.scrollHeight;
}

export function onInstallProgress(payload: SyncProgress, pct: number) {
  const fill = document.querySelector<HTMLElement>("#inst-fill");
  if (fill) fill.style.width = `${pct}%`;
  setText(document.querySelector("#inst-pct"), `${pct}%`);
  setText(document.querySelector("#inst-current"), payload.path);
  document.querySelector("#inst-step-current")?.classList.add("active");
  if (!document.querySelector("#inst-screen-progress")?.hidden) {
    appendInstLog(payload.path);
  }
}

function toggleForever(entry: CsDiffEntry) {
  if (instForever.has(entry.key)) {
    instForever.delete(entry.key);
    instExcluded.delete(entry.key);
  } else {
    instForever.add(entry.key);
    instExcluded.add(entry.key);
  }
  void invoke("save_exclusions", { host: instHost, keys: [...instForever] }).catch(() => undefined);
  renderSync();
}

function openInstContext(x: number, y: number, entry: CsDiffEntry) {
  instCtxEntry = entry;
  const menu = document.querySelector<HTMLElement>("#inst-context-menu");
  const btn = document.querySelector<HTMLElement>("#inst-context-toggle");
  if (!menu || !btn) return;
  btn.textContent = instForever.has(entry.key) ? "Скачивать всегда" : "Не скачивать всегда";
  menu.hidden = false;
  menu.style.left = `${Math.min(x, window.innerWidth - 230)}px`;
  menu.style.top = `${Math.min(y, window.innerHeight - 60)}px`;
}

interface TreeNode {
  name: string;
  path: string;
  children: TreeNode[];
  entries: CsDiffEntry[];
}

function buildTree(entries: CsDiffEntry[]): TreeNode {
  const root: TreeNode = { name: "", path: "", children: [], entries: [] };
  const byPath = new Map<string, TreeNode>();
  byPath.set("", root);
  const ensure = (path: string): TreeNode => {
    const existing = byPath.get(path);
    if (existing) return existing;
    const parentPath = path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "";
    const parent = ensure(parentPath);
    const node: TreeNode = { name: path.split("/").pop() ?? path, path, children: [], entries: [] };
    parent.children.push(node);
    byPath.set(path, node);
    return node;
  };
  for (const entry of entries) {
    const parts = entry.path.split("/").filter(Boolean);
    const dirParts = parts.slice(0, -1);
    let current = root;
    let currentPath = "";
    for (const part of dirParts) {
      currentPath = currentPath ? `${currentPath}/${part}` : part;
      current = ensure(currentPath);
    }
    current.entries.push(entry);
  }
  const sortNode = (node: TreeNode) => {
    node.children.sort((a, b) => a.name.localeCompare(b.name));
    node.entries.sort((a, b) => a.label.localeCompare(b.label));
    for (const child of node.children) sortNode(child);
  };
  sortNode(root);
  return root;
}

function collectEntries(node: TreeNode): CsDiffEntry[] {
  return [...node.entries, ...node.children.flatMap(collectEntries)];
}

function renderSync() {
  const tree = document.querySelector<HTMLElement>("#inst-tree");
  const diffBox = document.querySelector<HTMLElement>("#inst-diff");
  if (!tree || !diffBox) return;
  tree.replaceChildren();
  diffBox.replaceChildren();

  const visible = instDiff.filter((e) => !instExcluded.has(e.key) && !instForever.has(e.key));
  const missing = visible.filter((e) => e.typ === "missing").length;
  const update = visible.filter((e) => e.typ === "repair").length;
  const stale = visible.filter((e) => e.typ === "stale").length;
  setText(
    document.querySelector("#inst-summary"),
    visible.length === 0 ? "Всё актуально" : `Новых: ${missing} · обновится: ${update} · удалится: ${stale}`,
  );
  const required = visible.filter((e) => e.typ !== "stale").reduce((sum, e) => sum + e.size, 0);
  const diskEl = document.querySelector<HTMLElement>("#inst-disk");
  const lowSpace = instFree > 0 && required > instFree;
  setText(
    diskEl,
    instFree > 0 ? `Требуется: ${humanSize(required)} · свободно: ${humanSize(instFree)}` : `Требуется: ${humanSize(required)}`,
  );
  diskEl?.classList.toggle("bad", lowSpace);
  const goBtn = document.querySelector<HTMLButtonElement>("#inst-go");
  if (goBtn) goBtn.disabled = visible.length === 0 || lowSpace || deps.isInstalling();

  function renderNode(node: TreeNode, depth: number) {
    if (node.path !== "") {
      const all = collectEntries(node);
      const selectedCount = all.filter((e) => !instExcluded.has(e.key) && !instForever.has(e.key)).length;
      const collapsed = instCollapsed.has(node.path);
      const headRow = document.createElement("div");
      headRow.className = `tree-folder${collapsed ? " collapsed" : ""}`;
      headRow.style.paddingLeft = `${8 + depth * 18}px`;
      const chev = document.createElement("span");
      chev.className = "tree-chev";
      chev.innerHTML = chevSvg;
      headRow.addEventListener("click", (event) => {
        if ((event.target as Element).closest(".check-box")) return;
        if (collapsed) instCollapsed.delete(node.path);
        else instCollapsed.add(node.path);
        renderSync();
      });
      const folderCheck = document.createElement("button");
      folderCheck.type = "button";
      folderCheck.className = `check-box${selectedCount === all.length ? " on" : selectedCount > 0 ? " partial" : ""}`;
      folderCheck.innerHTML = selectedCount === all.length ? checkSvg : selectedCount > 0 ? minusSvg : "";
      folderCheck.addEventListener("click", () => {
        const selectAll = selectedCount !== all.length;
        for (const entry of all) {
          if (instForever.has(entry.key)) continue;
          if (selectAll) instExcluded.delete(entry.key);
          else instExcluded.add(entry.key);
        }
        renderSync();
      });
      const icon = document.createElement("span");
      icon.className = "tree-icon";
      icon.innerHTML = folderSvg;
      const folderName = document.createElement("span");
      folderName.textContent = node.name;
      headRow.append(chev, folderCheck, icon, folderName);
      tree.appendChild(headRow);
      if (collapsed) return;
    }

    for (const child of node.children) {
      renderNode(child, depth + 1);
    }

    for (const entry of node.entries) {
      const forever = instForever.has(entry.key);
      const excluded = forever || instExcluded.has(entry.key);
      const row = document.createElement("div");
      row.className = `tree-row${excluded ? " excluded" : ""}${forever ? " forever" : ""}`;
      row.style.paddingLeft = `${8 + (depth + 1) * 18 + 14}px`;
      row.addEventListener("contextmenu", (event) => {
        event.preventDefault();
        if ((event.target as Element).closest(".check-box")) {
          toggleForever(entry);
          return;
        }
        openInstContext(event.clientX, event.clientY, entry);
      });
      const spacer = document.createElement("span");
      spacer.className = "tree-spacer";
      const check = document.createElement("button");
      check.type = "button";
      check.className = `check-box${excluded ? "" : " on"}${forever ? " forever" : ""}`;
      check.innerHTML = forever ? crossSvg : excluded ? "" : checkSvg;
      check.addEventListener("click", () => {
        if (forever) {
          toggleForever(entry);
          return;
        }
        if (excluded) instExcluded.delete(entry.key);
        else instExcluded.add(entry.key);
        renderSync();
      });
      const icon = document.createElement("span");
      icon.className = "tile-icon";
      icon.innerHTML = entry.category === "mod" ? cubeSvg : fileIconSvg;
      const badgeText = entry.typ === "missing" ? "новый" : entry.typ === "repair" ? "обновится" : "удалится";
      const badge = document.createElement("span");
      badge.className = `badge ${entry.typ}`;
      badge.textContent = badgeText;
      const name = document.createElement("span");
      name.className = "tree-name";
      name.textContent = entry.label;
      const size = document.createElement("span");
      size.className = "tree-size mono";
      size.textContent = humanSize(entry.size);
      row.append(spacer, check, icon, name);
      if (forever) {
        const suffix = document.createElement("span");
        suffix.className = "tree-forever-suffix";
        suffix.textContent = "[не скачивать]";
        row.appendChild(suffix);
      }
      row.append(size, badge);
      tree.appendChild(row);
    }
  }

  renderNode(buildTree(instDiff), -1);

  if (visible.length === 0) {
    const empty = document.createElement("div");
    empty.className = "list-empty";
    empty.textContent = "Всё актуально";
    diffBox.appendChild(empty);
    return;
  }
  for (const entry of visible) {
    const line = document.createElement("div");
    const sign = entry.typ === "missing" ? "+" : entry.typ === "repair" ? "~" : "-";
    line.className = `diff-line ${entry.typ === "missing" ? "plus" : entry.typ === "repair" ? "tilde" : "minus"}`;
    const signEl = document.createElement("span");
    signEl.className = "sign";
    signEl.textContent = `${sign} `;
    const text = document.createElement("span");
    text.textContent = `${entry.label} (${humanSize(entry.size)})`;
    line.append(signEl, text);
    diffBox.appendChild(line);
  }
}

async function loadInstDiff() {
  const diff = await invoke<CsDiff>("clientsync_diff", {
    address: instAddress,
    gameDir: deps.getInstanceDir(),
    clean: false,
  });
  instDiff = diff.entries;
  instFree = diff.free_bytes;
  renderSync();
}

function resetInstSteps() {
  for (const el of document.querySelectorAll(".inst-step")) {
    el.classList.remove("active", "done");
  }
  const fill = document.querySelector<HTMLElement>("#inst-fill");
  if (fill) fill.style.width = "0%";
  setText(document.querySelector("#inst-pct"), "");
  setText(document.querySelector("#inst-current"), "—");
  const log = document.querySelector<HTMLElement>("#inst-log");
  if (log) log.replaceChildren();
  const done = document.querySelector<HTMLElement>("#inst-done");
  if (done) done.hidden = true;
  const cancel = document.querySelector<HTMLElement>("#inst-cancel");
  if (cancel) cancel.hidden = false;
}

export async function instConnect() {
  const retry = document.querySelector<HTMLButtonElement>("#inst-retry");
  const status = document.querySelector("#inst-addr-status");
  const errorEl = document.querySelector("#inst-addr-error");
  if (retry?.disabled || instConnecting) return;
  instConnecting = true;
  setText(errorEl, "");
  if (retry) retry.hidden = true;
  showInstScreen("address");
  setText(status, "Подключение...");
  try {
    let ping: CsPing | null = null;
    let pingError = "";
    for (let attempt = 0; attempt < 2 && !ping; attempt += 1) {
      try {
        ping = await invoke<CsPing>("clientsync_ping", { address: instAddress });
      } catch (e: unknown) {
        pingError = String(e);
        if (attempt === 0) await new Promise((resolve) => window.setTimeout(resolve, 800));
      }
    }
    if (!ping) throw new Error(pingError || "Сервер не отвечает");
    if (!ping.ok) {
      setText(status, "");
      setText(errorEl, "Это не сервер ClientSync");
      if (retry) retry.hidden = false;
      return;
    }
    if (ping.mc_version && ping.mc_version !== INST_TARGET_MC) {
      setText(document.querySelector("#inst-mismatch-title"), "Несовместимая версия");
      setText(
        document.querySelector("#inst-mismatch-text"),
        `Сборка предназначена для Minecraft ${ping.mc_version}.\nУ вас установлена версия ${INST_TARGET_MC}.\nУстановка невозможна.`,
      );
      showInstScreen("mismatch");
      return;
    }
    const loaderBad =
      (ping.loader !== "" && ping.loader.toLowerCase() !== INST_TARGET_LOADER) ||
      (ping.loader_version !== "" && !loaderMatches(ping.loader_version, INST_TARGET_LOADER_VERSION));
    if (loaderBad) {
      setText(document.querySelector("#inst-mismatch-title"), "Несовместимый загрузчик модов");
      setText(
        document.querySelector("#inst-mismatch-text"),
        `Сервер требует загрузчик ${ping.loader} версии ${ping.loader_version.trim()}.\nУ вас установлен ${INST_TARGET_LOADER} (${INST_TARGET_LOADER_VERSION}).\nУстановка невозможна.`,
      );
      showInstScreen("mismatch");
      return;
    }
    instHost = ping.host;
    const savedExclusions = await invoke<string[]>("load_exclusions", { host: ping.host }).catch(() => [] as string[]);
    instForever = new Set(savedExclusions);
    instExcluded = new Set();
    await loadInstDiff();
    instConnected = true;
    showInstScreen("sync");
  } catch (e: unknown) {
    setText(errorEl, String(e).slice(0, 120));
    if (retry) retry.hidden = false;
  } finally {
    instConnecting = false;
    if (retry) retry.disabled = false;
    setText(status, "");
  }
}

async function instInstall() {
  const btn = document.querySelector<HTMLButtonElement>("#inst-go");
  const errorEl = document.querySelector("#inst-error");
  if (!btn || btn.disabled || deps.isInstalling()) return;
  const dir = deps.getInstanceDir();
  setText(errorEl, "");
  if (!dir) {
    setText(document.querySelector("#inst-addr-error"), "Папка не выбрана");
    showInstScreen("address");
    return;
  }
  btn.disabled = true;
  btn.classList.add("loading");
  deps.setInstalling(true);
  resetInstSteps();
  showInstScreen("progress");
  appendInstLog("Подготовка…");
  try {
    await invoke("clientsync_install", {
      address: instAddress,
      gameDir: dir,
      excludedKeys: [...new Set([...instExcluded, ...instForever])],
      clean: false,
    });
    for (const el of document.querySelectorAll(".inst-step")) {
      el.classList.remove("active");
      el.classList.add("done");
    }
    const fill = document.querySelector<HTMLElement>("#inst-fill");
    if (fill) fill.style.width = "100%";
    setText(document.querySelector("#inst-pct"), "100%");
    appendInstLog("Готово");
    const doneBtn = document.querySelector<HTMLElement>("#inst-done");
    if (doneBtn) doneBtn.hidden = false;
    const cancelBtn = document.querySelector<HTMLElement>("#inst-cancel");
    if (cancelBtn) cancelBtn.hidden = true;
    localStorage.setItem("errnicraft.instAddress", instAddress);
    await deps.onInstalledToInstance();
  } catch (e: unknown) {
    const text = String(e);
    const cancelBtn = document.querySelector<HTMLElement>("#inst-cancel");
    if (cancelBtn) cancelBtn.hidden = true;
    if (text.includes("cancelled")) {
      resetInstSteps();
      showInstScreen("sync");
      await loadInstDiff().catch(() => undefined);
    } else {
      setText(errorEl, text.slice(0, 120));
      resetInstSteps();
      const cancelAfterError = document.querySelector<HTMLElement>("#inst-cancel");
      if (cancelAfterError) cancelAfterError.hidden = true;
    }
  } finally {
    btn.disabled = false;
    btn.classList.remove("loading");
    deps.setInstalling(false);
  }
}

export function initInstaller(d: InstallerDeps) {
  deps = d;
  instAddress = localStorage.getItem("errnicraft.instAddress") || DEFAULT_ADDRESS;

  document.querySelector("#inst-retry")?.addEventListener("click", () => {
    void instConnect();
  });
  document.querySelector("#inst-mismatch-back")?.addEventListener("click", () => {
    deps.goHome();
  });
  document.querySelector("#inst-back")?.addEventListener("click", () => {
    deps.goHome();
  });
  document.querySelector("#inst-done")?.addEventListener("click", () => {
    showInstScreen("address");
    deps.goHome();
  });
  document.querySelector("#inst-go")?.addEventListener("click", () => {
    void instInstall();
  });
  document.querySelector("#inst-context-toggle")?.addEventListener("click", () => {
    const menu = document.querySelector<HTMLElement>("#inst-context-menu");
    if (menu) menu.hidden = true;
    if (instCtxEntry) toggleForever(instCtxEntry);
  });
  document.addEventListener("click", (event) => {
    if (!event.target || !(event.target instanceof Element)) return;
    if (!event.target.closest("#inst-context-menu")) {
      const menu = document.querySelector<HTMLElement>("#inst-context-menu");
      if (menu) menu.hidden = true;
    }
  });
}

export function maybeAutoConnect() {
  if (!instConnected) void instConnect();
}

export function refreshInstallerDiff() {
  if (instConnected) void loadInstDiff().catch(() => undefined);
}

export function currentInstAddress(): string {
  return instAddress;
}
