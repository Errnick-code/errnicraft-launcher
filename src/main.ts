import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow } from "@tauri-apps/api/window";
import iconUrl from "./assets/icon.png";
import { initInstaller, maybeAutoConnect, onInstallProgress, currentInstAddress, refreshInstallerDiff } from "./installer";
import type {
  Account,
  AppInfo,
  ContentEntry,
  CsPing,
  DirEntryView,
  InstallState,
  ServerStatus,
  SyncProgress,
  VersionCheck,
} from "./types";
import { humanSize, kindLabel, loaderMatches, makeAvatar } from "./util";
import "./styles.css";

const railLogoImg = document.querySelector<HTMLImageElement>("#rail-logo");
if (railLogoImg) railLogoImg.src = iconUrl;

document.addEventListener("contextmenu", (event) => {
  event.preventDefault();
});

const rail = document.querySelector<HTMLElement>("#rail");
const railInd = document.querySelector<HTMLElement>("#rail-ind");
const railBtns = [...document.querySelectorAll<HTMLButtonElement>(".rail-btn[data-page]")];
const pages = [...document.querySelectorAll<HTMLElement>(".page[data-page]")];

let indY = 0;
let indH = 0;
let indAnim: Animation | null = null;

function moveIndicator(btn: HTMLButtonElement) {
  if (!rail || !railInd) return;
  const railRect = rail.getBoundingClientRect();
  const rect = btn.getBoundingClientRect();
  if (!rect.height) return;
  const y = rect.top - railRect.top - rail.clientTop;
  const h = rect.height;
  railInd.style.opacity = "1";
  if (!indH || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    if (indAnim) {
      indAnim.cancel();
      indAnim = null;
    }
    railInd.style.transform = `translateY(${y}px)`;
    railInd.style.height = `${h}px`;
    indY = y;
    indH = h;
    return;
  }
  if (y === indY && h === indH) return;
  const currentRect = railInd.getBoundingClientRect();
  const fromY = currentRect.top - railRect.top - rail.clientTop;
  const fromH = currentRect.height;
  const top = Math.min(fromY, y);
  const bottom = Math.max(fromY + fromH, y + h);
  if (railInd.animate) {
    if (indAnim) {
      try {
        indAnim.cancel();
      } catch {}
    }
    indAnim = railInd.animate(
      [
        {
          transform: `translateY(${fromY}px) scaleY(1)`,
          height: `${fromH}px`,
          borderRadius: "14px",
        },
        {
          transform: `translateY(${top}px) scaleY(${Math.max(0.72, h / (bottom - top))})`,
          height: `${bottom - top}px`,
          borderRadius: "999px",
          offset: 0.42,
        },
        {
          transform: `translateY(${y}px) scaleY(1.06)`,
          height: `${h}px`,
          borderRadius: "14px",
          offset: 0.76,
        },
        {
          transform: `translateY(${y}px) scaleY(1)`,
          height: `${h}px`,
          borderRadius: "14px",
        },
      ],
      { duration: 460, easing: "cubic-bezier(.22,.61,.36,1)", fill: "both" },
    );
    const anim = indAnim;
    anim.onfinish = () => {
      railInd.style.transform = `translateY(${y}px) scaleY(1)`;
      railInd.style.height = `${h}px`;
      try {
        anim.cancel();
      } catch {}
      if (indAnim === anim) indAnim = null;
    };
  } else {
    railInd.style.transform = `translateY(${y}px) scaleY(1)`;
    railInd.style.height = `${h}px`;
  }
  indY = y;
  indH = h;
}

// Hold and drag along the rail: bubble grows slightly, tabs switch as it passes.
let railDragging = false;
let railDragIndex = -1;

for (const btn of railBtns) {
  btn.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    railDragging = true;
    railDragIndex = railBtns.indexOf(btn);
    railInd?.animate(
      [{ transform: `translateY(${indY}px) scaleY(1)` }, { transform: `translateY(${indY}px) scaleY(1.18)` }],
      { duration: 160, easing: "cubic-bezier(.22,.61,.36,1)", fill: "forwards" },
    );
    const page = btn.dataset.page;
    if (page) showPage(page);
  });
}

document.addEventListener("pointermove", (event) => {
  if (!railDragging || !rail) return;
  const railRect = rail.getBoundingClientRect();
  const cursorY = event.clientY - railRect.top;
  let nearest = -1;
  let nearestDist = Infinity;
  railBtns.forEach((b, i) => {
    const r = b.getBoundingClientRect();
    const c = r.top - railRect.top + r.height / 2;
    const d = Math.abs(c - cursorY);
    if (d < nearestDist) {
      nearestDist = d;
      nearest = i;
    }
  });
  if (nearest >= 0 && nearest !== railDragIndex) {
    railDragIndex = nearest;
    const page = railBtns[nearest]?.dataset.page;
    if (page) showPage(page);
  }
});

function endRailDrag() {
  if (!railDragging) return;
  railDragging = false;
  const btn = railBtns[railDragIndex] ?? railBtns.find((b) => b.classList.contains("active"));
  if (btn) moveIndicator(btn);
}

document.addEventListener("pointerup", endRailDrag);
document.addEventListener("pointercancel", endRailDrag);
window.addEventListener("blur", endRailDrag);

let lastPageIndex = Math.max(0, railBtns.findIndex((b) => b.classList.contains("active")));
let bottomGlassTimer = 0;
let bottomGlassAnim = 0;

function showPage(name: string) {
  if (document.querySelector(`.page[data-page="${name}"]`)?.classList.contains("active")) return;
  const btn = railBtns.find((b) => b.dataset.page === name);
  if (!btn) return;
  const pageIndex = railBtns.indexOf(btn);
  const fromRight = pageIndex >= lastPageIndex;
  lastPageIndex = pageIndex;
  for (const page of pages) {
    const on = page.dataset.page === name;
    page.classList.toggle("active", on);
    page.hidden = !on;
    if (on) {
      page.classList.remove("page-from-left", "page-from-right");
      void page.offsetHeight;
      page.classList.add(fromRight ? "page-from-right" : "page-from-left");
    }
  }
  for (const b of railBtns) b.classList.toggle("active", b === btn);
  moveIndicator(btn);

  const wasInstActive = document.body.classList.contains("inst-active");
  document.body.classList.toggle("inst-active", name === "installer");
  if (wasInstActive !== (name === "installer")) {
    const bar = document.querySelector<HTMLElement>(".bottombar");
    const from = name === "installer" ? "-92px" : "92px";
    bar?.querySelectorAll<HTMLElement>(":scope > *").forEach((el) => {
      el.animate([{ transform: `translateY(${from})` }, { transform: "translateY(0px)" }], {
        duration: 180,
        easing: "cubic-bezier(.2, 0, 0, 1)",
      });
    });
  }
  trackBottomGlass();
  window.clearTimeout(bottomGlassTimer);
  bottomGlassTimer = window.setTimeout(() => {
    applyLiquidGlassToBottomBar();
    applyGlassLayers();
  }, 420);
  if (name === "installer") {
    maybeAutoConnect();
    refreshInstallerDiff();
  }
  if (name === "logs") {
    logStickBottom = true;
    void loadLog();
    requestAnimationFrame(() => {
      const panel = document.querySelector<HTMLElement>("#log-view");
      if (panel) panel.scrollTop = panel.scrollHeight;
      updateLogBottomBtn();
    });
  }
  if (name === "files") void loadFolders();
  if (name === "content") void loadContent();
}

for (const btn of railBtns) {
  btn.addEventListener("click", () => {
    const name = btn.dataset.page;
    if (name) showPage(name);
  });
}

document.addEventListener("pointerdown", (event) => {
  const target = (event.target as Element).closest?.("button") as HTMLButtonElement | null;
  if (!target || target.disabled || target.classList.contains("no-ripple") || target.classList.contains("lv-row")) return;
  const rect = target.getBoundingClientRect();
  const diameter = Math.max(rect.width, rect.height) * 2;
  const ink = document.createElement("span");
  ink.className = "ripple-ink";
  ink.style.width = `${diameter}px`;
  ink.style.height = `${diameter}px`;
  ink.style.left = `${event.clientX - rect.left}px`;
  ink.style.top = `${event.clientY - rect.top}px`;
  target.classList.add("has-ripple");
  target.appendChild(ink);
  window.setTimeout(() => {
    ink.remove();
    if (!target.querySelector(".ripple-ink")) target.classList.remove("has-ripple");
  }, 560);
});

function liquidGlassMap(height: number, width: number, radius: number, depth: number): string {
  return (
    "data:image/svg+xml;utf8," +
    encodeURIComponent(`<svg height="${height}" width="${width}" viewBox="0 0 ${width} ${height}" xmlns="http://www.w3.org/2000/svg">
    <style>
        .mix { mix-blend-mode: screen; }
    </style>
    <defs>
        <linearGradient id="Y" x1="0" x2="0" y1="${Math.ceil((radius / height) * 15)}%" y2="${Math.floor(100 - (radius / height) * 15)}%">
            <stop offset="0%" stop-color="#0F0" />
            <stop offset="100%" stop-color="#000" />
        </linearGradient>
        <linearGradient id="X" x1="${Math.ceil((radius / width) * 15)}%" x2="${Math.floor(100 - (radius / width) * 15)}%" y1="0" y2="0">
            <stop offset="0%" stop-color="#F00" />
            <stop offset="100%" stop-color="#000" />
        </linearGradient>
    </defs>
    <rect x="0" y="0" height="${height}" width="${width}" fill="#808080" />
    <g filter="blur(2px)">
      <rect x="0" y="0" height="${height}" width="${width}" fill="#000080" />
      <rect x="0" y="0" height="${height}" width="${width}" fill="url(#Y)" class="mix" />
      <rect x="0" y="0" height="${height}" width="${width}" fill="url(#X)" class="mix" />
      <rect x="${depth}" y="${depth}" height="${height - 2 * depth}" width="${width - 2 * depth}" fill="#808080" rx="${radius}" ry="${radius}" filter="blur(${depth}px)" />
    </g>
</svg>`)
  );
}

function liquidGlassFilter(height: number, width: number, radius: number, depth: number, strength: number, chromaticAberration: number): string {
  return (
    "data:image/svg+xml;utf8," +
    encodeURIComponent(`<svg height="${height}" width="${width}" viewBox="0 0 ${width} ${height}" xmlns="http://www.w3.org/2000/svg">
    <defs>
        <filter id="displace" color-interpolation-filters="sRGB">
            <feImage x="0" y="0" height="${height}" width="${width}" href="${liquidGlassMap(height, width, radius, depth)}" result="displacementMap" />
            <feDisplacementMap transform-origin="center" in="SourceGraphic" in2="displacementMap" scale="${strength + chromaticAberration * 2}" xChannelSelector="R" yChannelSelector="G" />
            <feColorMatrix type="matrix" values="1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0" result="displacedR" />
            <feDisplacementMap in="SourceGraphic" in2="displacementMap" scale="${strength + chromaticAberration}" xChannelSelector="R" yChannelSelector="G" />
            <feColorMatrix type="matrix" values="0 0 0 0 0 0 1 0 0 0 0 0 0 0 0 0 0 0 1 0" result="displacedG" />
            <feDisplacementMap in="SourceGraphic" in2="displacementMap" scale="${strength}" xChannelSelector="R" yChannelSelector="G" />
            <feColorMatrix type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 0 0 0 1 0" result="displacedB" />
              <feBlend in="displacedR" in2="displacedG" mode="screen"/>
              <feBlend in2="displacedB" mode="screen"/>
        </filter>
    </defs>
</svg>`) +
    "#displace"
  );
}

function applyLiquidGlassToHomeTiles(force = false) {
  const tiles = [...document.querySelectorAll<HTMLElement>(".home-action")];
  const homePage = document.querySelector(".page[data-page='home']");
  if (!homePage) return;
  tiles.forEach((tile, index) => {
    const rect = tile.getBoundingClientRect();
    if (rect.width < 10 || rect.height < 10) return;
    const width = Math.round(rect.width);
    const height = Math.round(rect.height);
    const key = `${width}x${height}`;
    if (!force && tile.dataset.lgKey === key) return;
    tile.dataset.lgKey = key;
    const radius = 20;
    const depth = 3;
    const strength = 15;
    const chromaticAberration = 1;
    const map = liquidGlassMap(height, width, radius, depth);
    const filterId = `lg-d-${index}`;
    document.getElementById(filterId)?.closest("svg")?.remove();
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("width", "0");
    svg.setAttribute("height", "0");
    svg.style.position = "absolute";
    svg.innerHTML = `<defs><filter id="${filterId}" color-interpolation-filters="sRGB" x="-12%" y="-12%" width="124%" height="124%">
      <feImage x="-8" y="-8" width="${width + 16}" height="${height + 16}" href="${map}" result="m" preserveAspectRatio="none"/>
      <feDisplacementMap in="SourceGraphic" in2="m" scale="${strength + chromaticAberration * 2}" xChannelSelector="R" yChannelSelector="G" result="dR"/>
      <feColorMatrix in="dR" type="matrix" values="1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0" result="r"/>
      <feDisplacementMap in="SourceGraphic" in2="m" scale="${strength + chromaticAberration}" xChannelSelector="R" yChannelSelector="G" result="dG"/>
      <feColorMatrix in="dG" type="matrix" values="0 0 0 0 0 0 1 0 0 0 0 0 0 0 0 0 0 0 1 0" result="g"/>
      <feDisplacementMap in="SourceGraphic" in2="m" scale="${strength}" xChannelSelector="R" yChannelSelector="G" result="dB"/>
      <feColorMatrix in="dB" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 0 0 0 1 0" result="b"/>
      <feBlend in="r" in2="g" mode="screen" result="rg"/>
      <feBlend in="rg" in2="b" mode="screen"/>
    </filter></defs>`;
    homePage.prepend(svg);
    const photo = tile.querySelector<HTMLElement>(".tile-photo");
    if (!photo) return;
    photo.style.filter = "none";
    photo.style.backdropFilter = "none";
    (photo.style as CSSStyleDeclaration & { webkitBackdropFilter?: string }).webkitBackdropFilter = "none";
  });
}

function liquidGlassFilterDataUrl(height: number, width: number, radius: number, depth: number, strength: number, chromaticAberration: number): string {
  return (
    "data:image/svg+xml;utf8," +
    encodeURIComponent(`<svg height="${height}" width="${width}" viewBox="0 0 ${width} ${height}" xmlns="http://www.w3.org/2000/svg">
    <defs>
        <filter id="displace" color-interpolation-filters="sRGB">
            <feImage x="0" y="0" height="${height}" width="${width}" href="${liquidGlassMap(height, width, radius, depth)}" result="displacementMap" />
            <feDisplacementMap transform-origin="center" in="SourceGraphic" in2="displacementMap" scale="${strength + chromaticAberration * 2}" xChannelSelector="R" yChannelSelector="G" />
            <feColorMatrix type="matrix" values="1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0" result="displacedR" />
            <feDisplacementMap in="SourceGraphic" in2="displacementMap" scale="${strength + chromaticAberration}" xChannelSelector="R" yChannelSelector="G" />
            <feColorMatrix type="matrix" values="0 0 0 0 0 0 1 0 0 0 0 0 0 0 0 0 0 0 1 0" result="displacedG" />
            <feDisplacementMap in="SourceGraphic" in2="displacementMap" scale="${strength}" xChannelSelector="R" yChannelSelector="G" />
            <feColorMatrix type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 0 0 0 1 0" result="displacedB" />
              <feBlend in="displacedR" in2="displacedG" mode="screen"/>
              <feBlend in2="displacedB" mode="screen"/>
        </filter>
    </defs>
</svg>`) +
    "#displace"
  );
}

function applyLiquidGlassToBottomBar() {
  const bar = document.querySelector<HTMLElement>(".bottombar");
  const glassLayer = bar?.querySelector<HTMLElement>(".bottombar-glass");
  if (!bar || !glassLayer) return;
  const rect = bar.getBoundingClientRect();
  if (rect.width < 10 || rect.height < 10) return;
  const width = Math.round(rect.width);
  const height = Math.round(rect.height);
  const key = `${width}x${height}`;
  if (glassLayer.dataset.lgKey === key) return;
  glassLayer.dataset.lgKey = key;
  const radius = 16;
  if (HAS_BACKDROP_URL) {
    const filterUrl = liquidGlassFilterDataUrl(height, width, radius, 10, 100, 2);
    const value = `url("${filterUrl}") saturate(1.5) brightness(1.1)`;
    glassLayer.style.backdropFilter = value;
    (glassLayer.style as CSSStyleDeclaration & { webkitBackdropFilter?: string }).webkitBackdropFilter = value;
  } else {
    const fallback = `blur(${Math.max(2, width / 10)}px) saturate(180%)`;
    glassLayer.style.backdropFilter = fallback;
    (glassLayer.style as CSSStyleDeclaration & { webkitBackdropFilter?: string }).webkitBackdropFilter = fallback;
  }
}

function trackBottomGlass() {
  cancelAnimationFrame(bottomGlassAnim);
  const started = performance.now();
  const step = () => {
    applyLiquidGlassToBottomBar();
    if (performance.now() - started < 500) bottomGlassAnim = requestAnimationFrame(step);
  };
  bottomGlassAnim = requestAnimationFrame(step);
}

const HAS_BACKDROP_URL = true;

function applyDisplacementTo(el: HTMLElement, filterId: string, radius: number, depth: number, strength: number, cab: number) {
  const rect = el.getBoundingClientRect();
  if (rect.width < 10 || rect.height < 10) return;
  const width = Math.round(rect.width);
  const height = Math.round(rect.height);
  const key = `${width}x${height}`;
  if (el.dataset.lgKey === key) return;
  el.dataset.lgKey = key;
  void filterId;
  const target = el;
  if (!HAS_BACKDROP_URL) {
    const fallback = `blur(${Math.max(2, width / 10)}px) saturate(180%)`;
    target.style.backdropFilter = fallback;
    (target.style as CSSStyleDeclaration & { webkitBackdropFilter?: string }).webkitBackdropFilter = fallback;
    return;
  }
  const filterUrl = liquidGlassFilterDataUrl(height, width, radius, depth, strength, cab);
  const value = `url("${filterUrl}") saturate(1.5) brightness(1.1)`;
  target.style.backdropFilter = value;
  (target.style as CSSStyleDeclaration & { webkitBackdropFilter?: string }).webkitBackdropFilter = value;
}


function applyGlassLayers() {
  ensureGlassLayers();
  const hosts = document.querySelectorAll<HTMLElement>(
    ".card, .log-panel, .online-card, .inst-progress-card, .sync-pane, .java-card, .account-row, .dropdown, .dl-panel, .modal-box, #tg-chat",
  );
  hosts.forEach((host) => {
    const layer = host.querySelector<HTMLElement>(".glass-layer, .online-glass");
    if (layer) {
      layer.style.backdropFilter = "none";
      (layer.style as CSSStyleDeclaration & { webkitBackdropFilter?: string }).webkitBackdropFilter = "none";
    }
    host.style.backdropFilter = "none";
    (host.style as CSSStyleDeclaration & { webkitBackdropFilter?: string }).webkitBackdropFilter = "none";
  });
}

function ensureGlassLayers() {
  const hosts = document.querySelectorAll<HTMLElement>(
    ".card, .log-panel, .online-card, .inst-progress-card, .sync-pane, .java-card, .account-row, .dropdown, .dl-panel, .modal-box, #tg-chat, .bottombar",
  );
  hosts.forEach((host) => {
    if (host.querySelector(":scope > .glass-layer, :scope > .bottombar-glass, :scope > .online-glass")) return;
    const layer = document.createElement("span");
    layer.className = "glass-layer";
    layer.setAttribute("aria-hidden", "true");
    host.prepend(layer);
  });
}


requestAnimationFrame(applyLiquidGlassToHomeTiles);
requestAnimationFrame(applyLiquidGlassToBottomBar);
requestAnimationFrame(applyGlassLayers);
window.addEventListener("resize", () => {
  document.querySelectorAll(".home-action").forEach((t) => {
    (t as HTMLElement).dataset.lgKey = "";
  });
  const bar = document.querySelector<HTMLElement>(".bottombar");
  const glass = bar?.querySelector<HTMLElement>(".bottombar-glass");
  if (glass) glass.dataset.lgKey = "";
  document.querySelectorAll<HTMLElement>(".glass-layer, .online-glass").forEach((el) => {
    el.dataset.lgKey = "";
  });
  requestAnimationFrame(applyLiquidGlassToHomeTiles);
  requestAnimationFrame(applyLiquidGlassToBottomBar);
  requestAnimationFrame(applyGlassLayers);
});

document.querySelector(".bottombar")?.addEventListener("transitionend", (event) => {
  if (event.propertyName !== "max-height" && event.propertyName !== "height") return;
  const glass = document.querySelector<HTMLElement>(".bottombar-glass");
  if (glass) glass.dataset.lgKey = "";
  applyLiquidGlassToBottomBar();
});

document.querySelectorAll(".home-action").forEach((buttonEl) => {
  const button = buttonEl as HTMLElement;
  let targetX = 0;
  let targetY = 0;
  let currentX = 0;
  let currentY = 0;
  let raf = 0;
  const step = () => {
    currentX += (targetX - currentX) * 0.35;
    currentY += (targetY - currentY) * 0.35;
    button.style.transform = `perspective(900px) rotateX(${currentX.toFixed(3)}deg) rotateY(${currentY.toFixed(3)}deg)`;
    if (Math.abs(targetX - currentX) > 0.01 || Math.abs(targetY - currentY) > 0.01) {
      raf = requestAnimationFrame(step);
    } else {
      raf = 0;
    }
  };
  const kick = () => {
    if (!raf) raf = requestAnimationFrame(step);
  };
  document.addEventListener("pointermove", (event) => {
    const rect = button.getBoundingClientRect();
    const cx = rect.left + rect.width / 2;
    const cy = rect.top + rect.height / 2;
    const halfW = (rect.width * 1.25) / 2;
    const halfH = (rect.height * 1.25) / 2;
    const dx = event.clientX - cx;
    const dy = event.clientY - cy;
    if (Math.abs(dx) > halfW || Math.abs(dy) > halfH) {
      targetX = 0;
      targetY = 0;
    } else {
      const nx = halfW > 0 ? dx / halfW : 0;
      const ny = halfH > 0 ? dy / halfH : 0;
      targetY = nx * 8;
      targetX = -ny * 8;
    }
    kick();
  });
});

// Play button: tilts toward the cursor like the tiles, but gentler.
{
  const play = document.querySelector<HTMLElement>("#play");
  if (play) {
    let targetX = 0;
    let targetY = 0;
    let currentX = 0;
    let currentY = 0;
    let raf = 0;
    const step = () => {
      currentX += (targetX - currentX) * 0.35;
      currentY += (targetY - currentY) * 0.35;
      play.style.transform = `perspective(700px) rotateX(${currentX.toFixed(3)}deg) rotateY(${currentY.toFixed(3)}deg)`;
      if (Math.abs(targetX - currentX) > 0.01 || Math.abs(targetY - currentY) > 0.01) {
        raf = requestAnimationFrame(step);
      } else {
        raf = 0;
      }
    };
    const kick = () => {
      if (!raf) raf = requestAnimationFrame(step);
    };
    document.addEventListener("pointermove", (event) => {
      const rect = play.getBoundingClientRect();
      const cx = rect.left + rect.width / 2;
      const cy = rect.top + rect.height / 2;
      const halfW = (rect.width * 1.25) / 2;
      const halfH = (rect.height * 1.25) / 2;
      const dx = event.clientX - cx;
      const dy = event.clientY - cy;
      if (Math.abs(dx) > halfW || Math.abs(dy) > halfH) {
        targetX = 0;
        targetY = 0;
      } else {
        const nx = halfW > 0 ? dx / halfW : 0;
        const ny = halfH > 0 ? dy / halfH : 0;
        targetY = nx * 6;
        targetX = -ny * 6;
      }
      kick();
    });
  }
}

for (const overlay of document.querySelectorAll<HTMLElement>(".modal-overlay")) {
  document.body.appendChild(overlay);
}


const win = getCurrentWindow();
document.querySelector(".topbar")?.addEventListener("mousedown", (event) => {
  if (event.button !== 0) return;
  if ((event.target as Element).closest("button")) return;
  void win.startDragging().catch(() => undefined);
});
document.querySelector("#win-min")?.addEventListener("click", () => void win.minimize());
document.querySelector("#win-close")?.addEventListener("click", () => {
  if (installing) {
    const modal = document.querySelector<HTMLElement>("#close-modal");
    if (modal) modal.hidden = false;
    return;
  }
  void win.close();
});

function setText(el: Element | null, text: string) {
  if (el) el.textContent = text;
}

let activeAccount: Account | null = null;
let accountsCache: Account[] = [];
let install: InstallState = { installed: false, pack_version: null, minecraft: null, fabric_loader: null, fabric_api: null };
let instanceDir = "";
let updateAvailable = false;
let downloading = false;
let installing = false;
let bootReady = false;
let accountsLoaded = false;
let installLoaded = false;
let gameRunning = false;
let dlDone = 0;
let dlTotal = 0;
let dlLastBytes = -1;
let dlLastTime = 0;
let dlSpeed = 0;
let bottomError = "";
let ramMb = Number(localStorage.getItem("errnicraft.ramMb") ?? "4096") || 4096;
let contentEntries: ContentEntry[] = [];
let kindFilter = "all";
let sortDesc = false;
let logLinesCache: string[] = [];
let currentLogFile = "latest.log";
let logStickBottom = true;
let logRenderSig = "";
let logFilter = "all";
let logTimer: number | undefined;

const playSvg = `<svg viewBox="0 0 24 24" fill="currentColor"><path d="M7 4.5v15l13-7.5z"/></svg>`;
const stopSvg = `<svg viewBox="0 0 24 24" fill="currentColor"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>`;

function setInstalling(value: boolean) {
  installing = value;
  void invoke("set_installing_state", { value }).catch(() => undefined);
  document.querySelector<HTMLElement>(".bottombar")?.classList.toggle("installing", value);
  if (!value) {
    const fill = document.querySelector<HTMLElement>("#bottom-progress-fill");
    if (fill) {
      fill.style.opacity = "0";
      window.setTimeout(() => {
        fill.style.width = "0%";
        fill.style.opacity = "";
      }, 850);
    }
    for (const id of ["#bottom-progress-text", "#bottom-progress-text-over"]) {
      const textEl = document.querySelector<HTMLElement>(id);
      if (textEl) textEl.style.opacity = "";
    }
  }
  const btn = document.querySelector<HTMLElement>("#download-btn");
  if (btn) btn.hidden = !value;
  const instGo = document.querySelector<HTMLButtonElement>("#inst-go");
  if (instGo && value) instGo.disabled = true;
  if (!value) {
    const syncScreen = document.querySelector<HTMLElement>("#inst-screen-sync");
    if (syncScreen && !syncScreen.hidden) refreshInstallerDiff();
  }
  if (!value) {
    const panel = document.querySelector<HTMLElement>("#dl-panel");
    if (panel) panel.hidden = true;
    dlLastBytes = -1;
    dlSpeed = 0;
  }
  refreshBottom();
}

function setBottomSub(text: string, isError = false) {
  const el = document.querySelector("#bottom-sub");
  setText(el, text);
  el?.classList.toggle("err", isError);
}

function refreshBottom() {
  setText(
    document.querySelector("#pack-sub"),
    !bootReady
      ? "Проверка сборки…"
      : install.installed
        ? `Установлена${install.pack_version ? ` · ${install.pack_version}` : ""}`
        : "Не установлена",
  );
  const label = document.querySelector("#play-label");
  const play = document.querySelector<HTMLButtonElement>("#play");
  const avatarWrap = document.querySelector<HTMLElement>("#bottom-avatar-wrap");

  if (avatarWrap) {
    avatarWrap.replaceChildren();
    avatarWrap.hidden = !activeAccount;
    if (activeAccount) avatarWrap.appendChild(makeAvatar(activeAccount, false));
  }

  setText(
    document.querySelector("#bottom-nick"),
    !bootReady && !accountsLoaded
      ? "Загрузка аккаунтов…"
      : activeAccount
        ? `${activeAccount.name} · ${activeAccount.kind === "microsoft" ? "Microsoft" : "Офлайн"}`
        : "Аккаунт не выбран",
  );

  if (!play || !label) return;
  play.classList.remove("loading");

  if (!bootReady) {
    label.textContent = "Загрузка…";
    play.disabled = true;
    play.classList.add("loading");
    if (!bottomError) {
      setBottomSub(
        accountsLoaded && installLoaded
          ? "Проверка версии сборки…"
          : accountsLoaded
            ? "Проверка сборки…"
            : installLoaded
              ? "Загрузка аккаунтов…"
              : "Проверка аккаунтов и сборки…",
      );
    }
    return;
  }

  if (installing && !downloading) {
    label.textContent = "Установка…";
    play.disabled = true;
    play.classList.add("loading");
    return;
  }

  const iconEl = document.querySelector<HTMLElement>("#play-icon");
  if (iconEl) iconEl.innerHTML = gameRunning ? stopSvg : playSvg;
  play.classList.toggle("stop", gameRunning && !installing && !downloading);
  if (gameRunning && !installing && !downloading) {
    label.textContent = "Остановить";
    play.disabled = false;
    if (!bottomError) setBottomSub("Игра запущена");
    return;
  }

  if (!activeAccount) {
    label.textContent = "Выбрать аккаунт";
    play.disabled = false;
    if (!bottomError) setBottomSub("");
    return;
  }
  if (downloading) {
    label.textContent = "Загрузка…";
    play.disabled = true;
    play.classList.add("loading");
    return;
  }
  play.disabled = false;
  if (!install.installed) {
    label.textContent = "Скачать сборку";
    if (!bottomError) setBottomSub("");
  } else if (updateAvailable) {
    label.textContent = "Обновить сборку";
    if (!bottomError) setBottomSub(install.pack_version ? `Сборка ${install.pack_version}` : "");
  } else {
    label.textContent = "Играть";
    if (!bottomError) setBottomSub(install.pack_version ? `Сборка ${install.pack_version}` : "");
  }
}

function accountError(text: string) {
  setText(document.querySelector("#account-error"), text);
}

function offlineError(text: string) {
  setText(document.querySelector("#offline-error"), text);
}

const bookmarkSvg = `<svg viewBox="0 0 24 24" fill="currentColor"><path d="M19 21l-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/></svg>`;
const cubeSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73z"/><path d="M12 22V12"/><path d="m3.3 7 7.703 4.734a2 2 0 0 0 1.994 0L20.7 7"/><path d="m7.5 4.27 9 5.15"/></svg>`;
const folderSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/></svg>`;
const imageSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21"/></svg>`;
const trashSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/></svg>`;
const dotsSvg = `<svg viewBox="0 0 24 24" fill="currentColor"><circle cx="12" cy="5" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="12" cy="19" r="1.8"/></svg>`;
const scrollSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M15 12h-5"/><path d="M15 8h-5"/><path d="M19 17V5a2 2 0 0 0-2-2H4"/><path d="M8 21h12a2 2 0 0 0 2-2v-1a1 1 0 0 0-1-1H11a1 1 0 0 0-1 1v1a2 2 0 1 1-4 0V5a2 2 0 1 0-4 0v2a1 1 0 0 0 1 1h3"/></svg>`;

function closeRowMenus() {
  for (const menu of document.querySelectorAll<HTMLElement>(".row-menu")) {
    menu.hidden = true;
  }
}

document.addEventListener("click", (event) => {
  if (!event.target || !(event.target instanceof Element)) return;
  if (!event.target.closest(".row-actions")) closeRowMenus();
  if (!event.target.closest(".dl-wrap")) {
    const panel = document.querySelector<HTMLElement>("#dl-panel");
    if (panel) panel.hidden = true;
  }
});

function makeRowMenu(onOpen: () => void): HTMLElement {
  const menu = document.createElement("div");
  menu.className = "row-menu";
  menu.hidden = true;
  const btn = document.createElement("button");
  btn.type = "button";
  btn.textContent = "Открыть папку";
  btn.addEventListener("click", (event) => {
    event.stopPropagation();
    menu.hidden = true;
    onOpen();
  });
  menu.appendChild(btn);
  return menu;
}

let pendingDeleteAccount: Account | null = null;

async function renderAccounts() {
  const list = document.querySelector<HTMLElement>("#account-list");
  if (!list) return;

  const accounts = await invoke<Account[]>("list_accounts").catch(() => [] as Account[]);
  accountsCache = accounts;
  activeAccount = accounts.find((a) => a.active) ?? null;
  list.replaceChildren();

  const setName = document.querySelector("#set-acc-name");
  const setKind = document.querySelector("#set-acc-kind");
  const setAvatar = document.querySelector<HTMLImageElement>("#set-acc-avatar");
  const railIcon = document.querySelector<HTMLElement>("#rail-acc-icon");
  const railAvatar = document.querySelector<HTMLImageElement>("#rail-acc-avatar");
  if (railIcon) railIcon.hidden = !!activeAccount;
  if (railAvatar) {
    railAvatar.hidden = !activeAccount;
    if (activeAccount) {
      railAvatar.src = `https://minotar.net/helm/${encodeURIComponent(activeAccount.name)}/48.png`;
    } else {
      railAvatar.removeAttribute("src");
    }
  }
  if (activeAccount) {
    setText(setName, activeAccount.name);
    setText(setKind, kindLabel(activeAccount));
    if (setAvatar) {
      setAvatar.hidden = false;
      setAvatar.src = `https://minotar.net/helm/${encodeURIComponent(activeAccount.name)}/40.png`;
    }
  } else {
    setText(setName, "Аккаунт не выбран");
    setText(setKind, "—");
    if (setAvatar) {
      setAvatar.hidden = true;
      setAvatar.removeAttribute("src");
    }
  }

  if (accounts.length === 0) {
    const empty = document.createElement("div");
    empty.className = "account-empty";
    empty.textContent = "Аккаунтов нет — добавьте справа";
    list.appendChild(empty);
  }

  for (const [index, account] of accounts.entries()) {
    const row = document.createElement("button");
    row.type = "button";
    row.className = `account-row${account.active ? " selected" : ""}`;
    row.style.animationDelay = `${index * 45}ms`;

    const wrap = document.createElement("span");
    wrap.className = "avatar-wrap";
    wrap.appendChild(makeAvatar(account, false));

    const info = document.createElement("span");
    info.className = "account-info";
    const name = document.createElement("span");
    name.className = "account-name";
    name.textContent = account.name;
    const kind = document.createElement("span");
    kind.className = "account-kind";
    kind.textContent = kindLabel(account);
    info.append(name, kind);

    const delBtn = document.createElement("span");
    delBtn.className = "icon-btn acc-del";
    delBtn.innerHTML = trashSvg;
    delBtn.addEventListener("click", (event) => {
      event.stopPropagation();
      pendingDeleteAccount = account;
      setText(document.querySelector("#acc-delete-text"), `Аккаунт «${account.name}» будет удалён.`);
      const modal = document.querySelector<HTMLElement>("#acc-delete-modal");
      if (modal) modal.hidden = false;
    });

    row.append(wrap, info, delBtn);
    row.addEventListener("click", () => {
      if (activeAccount?.id === account.id) return;
      void invoke<Account>("set_active_account", { id: account.id })
        .then(() => {
          accountError("");
          list.querySelectorAll(".account-row.selected").forEach((el) => el.classList.remove("selected"));
          row.classList.add("selected");
          activeAccount = account;
          refreshBottom();
          const railAvatar = document.querySelector<HTMLImageElement>("#rail-acc-avatar");
          const railIcon = document.querySelector<HTMLElement>("#rail-acc-icon");
          if (railIcon) railIcon.hidden = true;
          if (railAvatar) {
            railAvatar.hidden = false;
            railAvatar.src = `https://minotar.net/helm/${encodeURIComponent(account.name)}/48.png`;
          }
          const setAvatar = document.querySelector<HTMLImageElement>("#set-acc-avatar");
          if (setAvatar) {
            setAvatar.hidden = false;
            setAvatar.src = `https://minotar.net/helm/${encodeURIComponent(account.name)}/40.png`;
          }
          setText(document.querySelector("#set-acc-name"), account.name);
          setText(document.querySelector("#set-acc-kind"), kindLabel(account));
        })
        .catch((e: unknown) => accountError(String(e)));
    });
    list.appendChild(row);
  }

  refreshBottom();
}

document.addEventListener("click", (event) => {
  const target = event.target as Element;
  if (target.closest("#acc-delete-cancel")) {
    pendingDeleteAccount = null;
    const modal = document.querySelector<HTMLElement>("#acc-delete-modal");
    if (modal) modal.hidden = true;
    return;
  }
  if (target.id === "acc-delete-modal") {
    pendingDeleteAccount = null;
    (target as HTMLElement).hidden = true;
    return;
  }
  if (!target.closest("#acc-delete-confirm")) return;
  const account = pendingDeleteAccount;
  pendingDeleteAccount = null;
  const modal = document.querySelector<HTMLElement>("#acc-delete-modal");
  if (modal) modal.hidden = true;
  if (!account) return;
  void invoke("delete_account", { id: account.id })
    .then(() => {
      accountError("");
      return renderAccounts();
    })
    .catch((e: unknown) => accountError(String(e)));
});

const addMenu = document.querySelector<HTMLElement>("#add-menu");
const offlineModal = document.querySelector<HTMLElement>("#offline-modal");

function closeAddMenu() {
  if (addMenu) addMenu.hidden = true;
}

function validateNick(value: string): { ok: boolean; message: string; badChars: boolean } {
  if (/[^A-Za-z0-9_]/.test(value)) {
    return { ok: false, message: "Только латиница, цифры и _", badChars: true };
  }
  if (value.length < 3) {
    return { ok: false, message: "", badChars: false };
  }
  const taken = accountsCache.some(
    (a) => a.kind === "offline" && a.name.toLowerCase() === value.toLowerCase(),
  );
  if (taken) {
    return { ok: false, message: "Уже добавлен", badChars: false };
  }
  return { ok: true, message: "", badChars: false };
}

function refreshNickState(shake: boolean) {
  const input = document.querySelector<HTMLInputElement>("#offline-name");
  const counter = document.querySelector<HTMLElement>("#nick-counter");
  const submit = document.querySelector<HTMLButtonElement>("#offline-submit");
  if (!input) return;
  const value = input.value;
  const result = validateNick(value);
  setText(counter, `${value.length}/16`);
  counter?.classList.toggle("near", !result.badChars && value.length > 0 && value.length < 3);
  counter?.classList.toggle("bad", result.badChars || result.message === "Уже добавлен");
  input.classList.toggle("invalid", result.badChars || result.message === "Уже добавлен");
  offlineError(result.message);
  if (submit) submit.disabled = !result.ok;
  if (shake && result.badChars) {
    input.classList.remove("shake");
    void input.offsetHeight;
    input.classList.add("shake");
  }
}

function openOfflineModal() {
  closeAddMenu();
  if (offlineModal) offlineModal.hidden = false;
  const input = document.querySelector<HTMLInputElement>("#offline-name");
  if (input) {
    input.value = "";
    input.classList.remove("invalid", "shake");
  }
  refreshNickState(false);
  input?.focus();
}

function closeOfflineModal() {
  if (offlineModal) offlineModal.hidden = true;
}

document.querySelector("#add-account-btn")?.addEventListener("click", (event) => {
  event.stopPropagation();
  if (addMenu) addMenu.hidden = !addMenu.hidden;
});

document.addEventListener("click", (event) => {
  if (!event.target || !(event.target instanceof Element)) return;
  if (!event.target.closest("#add-wrap")) closeAddMenu();
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    closeAddMenu();
    closeOfflineModal();
    closeRowMenus();
    const closeModal = document.querySelector<HTMLElement>("#close-modal");
    if (closeModal) closeModal.hidden = true;
    const cancelModal = document.querySelector<HTMLElement>("#cancel-modal");
    if (cancelModal) cancelModal.hidden = true;
  }
});

document.querySelector("#add-offline")?.addEventListener("click", openOfflineModal);
document.querySelector("#offline-cancel")?.addEventListener("click", closeOfflineModal);
offlineModal?.addEventListener("click", (event) => {
  if (event.target === offlineModal) closeOfflineModal();
});

document.querySelector<HTMLInputElement>("#offline-name")?.addEventListener("input", (event) => {
  const input = event.currentTarget as HTMLInputElement;
  const cleaned = input.value.replace(/[^A-Za-z0-9_]/g, "");
  if (cleaned !== input.value) {
    input.value = cleaned;
    input.classList.remove("shake");
    void input.offsetHeight;
    input.classList.add("shake");
  }
  refreshNickState(false);
});

document.querySelector("#offline-form")?.addEventListener("submit", (event) => {
  event.preventDefault();
  const input = document.querySelector<HTMLInputElement>("#offline-name");
  const name = input?.value.trim() ?? "";
  if (!validateNick(name).ok) {
    refreshNickState(true);
    return;
  }
  void invoke<Account>("add_offline_account", { name })
    .then(() => {
      if (input) input.value = "";
      accountError("");
      closeOfflineModal();
      return renderAccounts();
    })
    .catch((e: unknown) => offlineError(String(e)));
});

document.querySelector("#ms-login")?.addEventListener("click", async () => {
  closeAddMenu();
  const btn = document.querySelector<HTMLButtonElement>("#ms-login");
  if (!btn || btn.disabled) return;
  accountError("");
  setText(document.querySelector("#ms-status"), "Войдите в аккаунт в открывшемся окне Microsoft");
  btn.disabled = true;
  btn.classList.add("loading");
  try {
    await invoke<Account>("microsoft_login");
    await renderAccounts();
  } catch (e: unknown) {
    const text = String(e);
    if (text !== "cancelled") accountError(text);
  } finally {
    btn.disabled = false;
    btn.classList.remove("loading");
    setText(document.querySelector("#ms-status"), "");
  }
});

document.querySelector("#set-acc-change")?.addEventListener("click", () => showPage("account"));
document.querySelector("#home-gear")?.addEventListener("click", () => showPage("settings"));
document.querySelector("#tg-channel")?.addEventListener("click", () => {
  void invoke("open_url", { url: "https://t.me/Errnicraft" }).catch(() => undefined);
});
document.querySelector("#tg-chat")?.addEventListener("click", () => {
  void invoke("open_url", { url: "https://t.me/Errnicraft_chat" }).catch(() => undefined);
});
document.querySelector("#home-open-installer")?.addEventListener("click", () => showPage("installer"));
document.querySelector("#home-open-content")?.addEventListener("click", () => showPage("content"));

const RAM_MIN_MB = 5120;
const RAM_STEP_MB = 64;
const RAM_SNAPS = [6144, 8192, 12288, 16384];
let ramMaxMb = 16384;
let ramPrevRaw = ramMb;

function formatGb(mb: number): string {
  const gb = mb / 1024;
  return `${Number.isInteger(gb) ? gb : gb.toFixed(1)} ГБ`;
}

function normalizeRam(value: number): number {
  const snapped = RAM_MIN_MB + Math.round((value - RAM_MIN_MB) / RAM_STEP_MB) * RAM_STEP_MB;
  return Math.max(RAM_MIN_MB, Math.min(ramMaxMb, snapped));
}

function syncRamUi() {
  const range = document.querySelector<HTMLInputElement>("#ram-range");
  const valueInput = document.querySelector<HTMLInputElement>("#ram-value");
  if (range) {
    range.min = String(RAM_MIN_MB);
    range.max = String(ramMaxMb);
    range.step = String(RAM_STEP_MB);
    range.value = String(ramMb);
  }
  if (valueInput && document.activeElement !== valueInput) valueInput.value = String(ramMb);
  setText(document.querySelector("#ram-max-label"), formatGb(ramMaxMb));
  const pct = ramMaxMb > RAM_MIN_MB ? ((ramMb - RAM_MIN_MB) / (ramMaxMb - RAM_MIN_MB)) * 100 : 0;
  const fill = document.querySelector<HTMLElement>("#ram-fill");
  if (fill) fill.style.width = `${pct}%`;
  const filled = document.querySelector<HTMLElement>("#ram-snaps-filled");
  if (filled) filled.style.clipPath = `inset(-12px ${100 - pct}% -12px 0)`;
  const tickPoints: { point: number; major: boolean }[] = [];
  for (let point = 6144; point < ramMaxMb; point += 1024) {
    tickPoints.push({ point, major: RAM_SNAPS.includes(point) });
  }
  for (const containerId of ["#ram-snaps", "#ram-snaps-filled"]) {
    const container = document.querySelector<HTMLElement>(containerId);
    if (!container) continue;
    container.replaceChildren();
    for (const { point, major } of tickPoints) {
      const pct = ((point - RAM_MIN_MB) / (ramMaxMb - RAM_MIN_MB)) * 100;
      const snap = document.createElement("span");
      snap.className = `snap ${major ? "major" : "minor"}`;
      snap.style.left = `${pct}%`;
      container.appendChild(snap);
    }
  }
}

function setRam(mb: number) {
  ramMb = normalizeRam(mb);
  localStorage.setItem("errnicraft.ramMb", String(ramMb));
  syncRamUi();
}

let ramSnappedTo: number | null = null;

document.querySelector<HTMLInputElement>("#ram-range")?.addEventListener("input", (event) => {
  const parsed = Number((event.currentTarget as HTMLInputElement).value);
  const ENGAGE_MB = 160;
  const RELEASE_MB = 384;
  let value = parsed;
  if (ramSnappedTo !== null) {
    if (Math.abs(parsed - ramSnappedTo) > RELEASE_MB) {
      ramSnappedTo = null;
    } else {
      value = ramSnappedTo;
    }
  }
  if (ramSnappedTo === null) {
    for (const snapPoint of RAM_SNAPS) {
      if (Math.abs(snapPoint - parsed) <= ENGAGE_MB) {
        ramSnappedTo = snapPoint;
        value = snapPoint;
        break;
      }
    }
  }
  ramPrevRaw = parsed;
  setRam(value);
});

document.querySelector<HTMLInputElement>("#ram-value")?.addEventListener("change", (event) => {
  const parsed = Number((event.currentTarget as HTMLInputElement).value);
  if (Number.isFinite(parsed)) setRam(parsed);
});

const javaArgsInput = document.querySelector<HTMLInputElement>("#set-java-args");
if (javaArgsInput) javaArgsInput.value = localStorage.getItem("errnicraft.javaArgs") ?? "";
javaArgsInput?.addEventListener("input", () => {
  localStorage.setItem("errnicraft.javaArgs", javaArgsInput.value);
});

document.querySelector("#set-change-folder")?.addEventListener("click", async () => {
  const selected = await openDialog({ directory: true, multiple: false }).catch(() => null);
  if (typeof selected !== "string" || !selected) return;
  const moved = await invoke<string>("move_instance", { target: selected }).catch(() => null);
  if (!moved) return;
  instanceDir = moved;
  setText(document.querySelector("#set-instance-path"), moved);
  install = await invoke<InstallState>("get_install_state").catch(() => install);
  updateAvailable = false;
  await loadContent();
  await loadFolders();
  await loadLog();
  refreshBottom();
});

for (const toggleId of ["#set-minimize-toggle", "#set-close-toggle"]) {
  const toggle = document.querySelector<HTMLButtonElement>(toggleId);
  if (!toggle) continue;
  const storageKey = toggleId === "#set-minimize-toggle" ? "errnicraft.minimize" : "errnicraft.closeOnLaunch";
  toggle.classList.toggle("on", localStorage.getItem(storageKey) === "1");
  toggle.addEventListener("click", () => {
    const on = !toggle.classList.contains("on");
    toggle.classList.toggle("on", on);
    localStorage.setItem(storageKey, on ? "1" : "0");
  });
}

const kindFolder: Record<string, string> = {
  mods: "mods",
  resourcepacks: "resourcepacks",
  shaders: "shaderpacks",
};

function pluralMods(n: number): string {
  const word = n === 1 ? "мод" : n >= 2 && n <= 4 ? "мода" : "модов";
  return `${n} ${word}`;
}

interface ModApiInfo {
  icon: string;
  title: string;
  author: string;
  slug: string;
}

const modApiCache: Map<string, ModApiInfo> = (() => {
  try {
    const parsed = JSON.parse(localStorage.getItem("errnicraft.modApiCache") ?? "{}") as Record<string, ModApiInfo>;
    return new Map(Object.entries(parsed));
  } catch {
    return new Map();
  }
})();

function persistModApiCache() {
  try {
    localStorage.setItem("errnicraft.modApiCache", JSON.stringify(Object.fromEntries(modApiCache)));
  } catch {
    undefined;
  }
}

function applyModApi(row: HTMLElement, info: ModApiInfo) {
  if (info.icon) {
    const tile = row.querySelector<HTMLElement>(".tile");
    if (tile) {
      tile.replaceChildren();
      const img = document.createElement("img");
      img.className = "mod-icon";
      img.alt = "";
      img.draggable = false;
      img.src = info.icon;
      tile.appendChild(img);
    }
  }
  const nameEl = row.querySelector<HTMLElement>(".row-name");
  if (nameEl && info.title) {
    nameEl.textContent = info.title;
  }
  const authorEl = row.querySelector<HTMLElement>(".mod-author");
  if (authorEl) {
    authorEl.textContent = info.author;
    authorEl.hidden = !info.author;
  }
}

async function enrichMods(entries: ContentEntry[]) {
  const missing = entries.filter((e) => e.kind === "mods" && e.mod_id && !modApiCache.has(e.mod_id));
  for (let i = 0; i < missing.length; i += 8) {
    const chunk = missing.slice(i, i + 8);
    await Promise.allSettled(
      chunk.map(async (entry) => {
        try {
          const project = await fetch(`https://api.modrinth.com/v2/project/${encodeURIComponent(entry.mod_id)}`).then((r) =>
            r.ok ? r.json() : null,
          );
          if (!project) return;
          let author = "";
          if (project.team_id) {
            const members = await fetch(`https://api.modrinth.com/v2/team/${project.team_id}/members`).then((r) =>
              r.ok ? r.json() : null,
            );
            if (Array.isArray(members) && members.length > 0) {
              const owner = members.find((m: { role?: string }) => m.role === "Owner") ?? members[0];
              author = owner?.user?.username ?? "";
            }
          }
          modApiCache.set(entry.mod_id, {
            icon: typeof project.icon_url === "string" ? project.icon_url : "",
            title: typeof project.title === "string" ? project.title : "",
            author,
            slug: typeof project.slug === "string" ? project.slug : "",
          });
        } catch {
          return;
        }
      }),
    );
    persistModApiCache();
    for (const entry of chunk) {
      const info = modApiCache.get(entry.mod_id);
      if (!info) continue;
      const row = document.querySelector<HTMLElement>(`[data-mod-id="${CSS.escape(entry.mod_id)}"]`);
      if (row) applyModApi(row, info);
    }
  }
}

let javaInstallationsCache: JavaInstallation[] = [];
let javaCurrentPath = "";

function javaMajorOf(path: string): number {
  const found = javaInstallationsCache.find((inst) => inst.path.toLowerCase() === path.toLowerCase());
  const versionText = found?.version ?? "";
  const major = Number(versionText.split(".")[0]);
  return Number.isFinite(major) ? major : 0;
}

function updateJavaUi() {
  setText(document.querySelector("#java-path-text"), javaCurrentPath || "Java не выбрана");
  const statusEl = document.querySelector<HTMLElement>("#java-status");
  const downloadBtn = document.querySelector<HTMLButtonElement>("#java-download");
  if (!statusEl) return;
  statusEl.replaceChildren();
  if (!javaCurrentPath) {
    statusEl.className = "java-status";
    if (downloadBtn) downloadBtn.hidden = false;
    return;
  }
  const major = javaMajorOf(javaCurrentPath);
  const valid = major === 25;
  statusEl.className = `java-status ${valid ? "valid" : "invalid"}`;
  const icon = document.createElement("span");
  icon.innerHTML = valid
    ? `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/></svg>`
    : `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m15 9-6 6M9 9l6 6"/></svg>`;
  const label = document.createElement("span");
  label.textContent = valid ? "Подходит" : "Не подходит";
  statusEl.append(icon, label);
  if (downloadBtn) downloadBtn.hidden = valid;
}

async function refreshJavaSection() {
  javaInstallationsCache = await invoke<JavaInstallation[]>("list_java_installations").catch(() => [] as JavaInstallation[]);
  javaCurrentPath = (await invoke<string | null>("find_java").catch(() => null)) ?? "";
  updateJavaUi();
}

function renderJavaModalList() {
  const list = document.querySelector<HTMLElement>("#java-list");
  if (!list) return;
  list.replaceChildren();
  if (javaInstallationsCache.length === 0) {
    const empty = document.createElement("div");
    empty.className = "list-empty";
    empty.textContent = "Java не найдена";
    list.appendChild(empty);
    return;
  }
  for (const inst of javaInstallationsCache) {
    const item = document.createElement("button");
    item.type = "button";
    item.className = `java-list-item${inst.path.toLowerCase() === javaCurrentPath.toLowerCase() ? " selected" : ""}`;
    const label = document.createElement("span");
    label.className = "jm-label";
    label.textContent = inst.label || inst.path;
    const sub = document.createElement("span");
    sub.className = "jm-path";
    sub.textContent = inst.path;
    item.append(label, sub);
    item.addEventListener("click", async () => {
      closeJavaModal();
      await invoke("select_java", { path: inst.path }).catch(() => undefined);
      javaCurrentPath = inst.path;
      updateJavaUi();
    });
    list.appendChild(item);
  }
}

function closeJavaModal() {
  const modal = document.querySelector<HTMLElement>("#java-modal");
  if (modal) modal.hidden = true;
}

function openJavaModal() {
  renderJavaModalList();
  const modal = document.querySelector<HTMLElement>("#java-modal");
  if (modal) modal.hidden = false;
}

document.querySelector("#java-detect-btn")?.addEventListener("click", () => {
  openJavaModal();
});
document.querySelector("#java-modal-close")?.addEventListener("click", closeJavaModal);
document.querySelector("#java-modal")?.addEventListener("click", (event) => {
  if (event.target === event.currentTarget) closeJavaModal();
});
document.querySelector("#java-browse-btn")?.addEventListener("click", async () => {
  const selected = await openDialog({ multiple: false, filters: [{ name: "Java", extensions: ["exe"] }] }).catch(() => null);
  if (typeof selected === "string" && selected) {
    closeJavaModal();
    await invoke("select_java", { path: selected }).catch(() => undefined);
    javaCurrentPath = selected;
    await refreshJavaSection();
  }
});
document.querySelector("#java-editpath-btn")?.addEventListener("click", () => {
  closeJavaModal();
  const input = document.querySelector<HTMLInputElement>("#java-path-input");
  const btn = document.querySelector<HTMLElement>("#java-path-btn");
  if (input) {
    input.hidden = false;
    input.value = javaCurrentPath;
    input.focus();
    input.select();
  }
  if (btn) btn.hidden = true;
});

document.querySelector("#java-path-btn")?.addEventListener("click", async () => {
  if (!javaCurrentPath) return;
  try {
    await navigator.clipboard.writeText(javaCurrentPath);
    setBottomSub("Путь к Java скопирован");
  } catch {
    setBottomSub("Не удалось скопировать путь", true);
  }
});

const javaPathInput = document.querySelector<HTMLInputElement>("#java-path-input");
async function commitJavaPath() {
  if (!javaPathInput || javaPathInput.hidden) return;
  const value = javaPathInput.value.trim();
  javaPathInput.hidden = true;
  document.querySelector<HTMLElement>("#java-path-btn")?.removeAttribute("hidden");
  if (value === javaCurrentPath) return;
  await invoke("select_java", { path: value || null }).catch(() => undefined);
  javaCurrentPath = value;
  await refreshJavaSection();
}
javaPathInput?.addEventListener("blur", () => void commitJavaPath());
javaPathInput?.addEventListener("keydown", (event) => {
  if (event.key === "Enter") {
    event.preventDefault();
    void commitJavaPath();
  } else if (event.key === "Escape") {
    if (javaPathInput) javaPathInput.hidden = true;
    document.querySelector<HTMLElement>("#java-path-btn")?.removeAttribute("hidden");
  }
});

document.querySelector("#java-download")?.addEventListener("click", async () => {
  const btn = document.querySelector<HTMLButtonElement>("#java-download");
  if (btn?.disabled) return;
  if (btn) btn.disabled = true;
  setInstalling(true);
  try {
    await invoke("ensure_java_download");
    await refreshJavaSection();
  } catch (e: unknown) {
    setBottomSub(String(e).slice(0, 90), true);
  } finally {
    if (btn) btn.disabled = false;
    setInstalling(false);
  }
});

let contentLoaded = false;

async function loadContent(force = false) {
  if (!force && contentLoaded) {
    renderContent();
    return;
  }
  if (!document.querySelector("#content-list")) return;
  contentEntries = await invoke<ContentEntry[]>("list_content").catch(() => [] as ContentEntry[]);
  contentLoaded = true;
  renderContent();
}

function renderContent() {
  const list = document.querySelector<HTMLElement>("#content-list");
  if (!list) return;
  const modsCount = contentEntries.filter((e) => e.kind === "mods").length;
  setText(document.querySelector("#content-count"), pluralMods(modsCount));
  setText(document.querySelector("#home-mods-chip"), modsCount ? pluralMods(modsCount) : "— модов");
  setText(document.querySelector("#pack-meta"), modsCount ? `${modsCount} модов · Fabric 0.155.5` : "—");

  const query = (document.querySelector<HTMLInputElement>("#content-search")?.value ?? "").toLowerCase();
  let filtered = kindFilter === "all" ? [...contentEntries] : contentEntries.filter((e) => e.kind === kindFilter);
  if (query) filtered = filtered.filter((e) => e.name.toLowerCase().includes(query));
  filtered.sort((a, b) => (sortDesc ? b.name.localeCompare(a.name) : a.name.localeCompare(b.name)));

  list.replaceChildren();
  if (filtered.length === 0) {
    const empty = document.createElement("div");
    empty.className = "list-empty";
    const tile = document.createElement("div");
    tile.className = "tile";
    tile.innerHTML = cubeSvg;
    const text = document.createElement("div");
    text.textContent = contentEntries.length === 0 ? "Сборка ещё не скачана" : "Ничего не найдено";
    empty.append(tile, text);
    list.appendChild(empty);
    return;
  }

  for (const [index, entry] of filtered.entries()) {
    const row = document.createElement("div");
    row.className = `content-row${entry.enabled ? "" : " disabled-row"}`;
    row.style.animationDelay = `${Math.min(index, 12) * 30}ms`;

    if (entry.mod_id) row.dataset.modId = entry.mod_id;
    const tile = document.createElement("div");
    tile.className = "tile";
    if (entry.icon_data) {
      const img = document.createElement("img");
      img.className = "mod-icon";
      img.alt = "";
      img.draggable = false;
      img.src = `data:image/png;base64,${entry.icon_data}`;
      tile.appendChild(img);
    } else {
      tile.innerHTML = entry.kind === "mods" ? cubeSvg : entry.kind === "resourcepacks" ? imageSvg : folderSvg;
    }

    const main = document.createElement("div");
    main.className = "row-main";
    const nameWrap = document.createElement("div");
    nameWrap.className = "row-info";
    const name = document.createElement("div");
    name.className = "row-name";
    name.textContent = entry.display_name || entry.name.replace(/\.(jar|zip)$/, "");
    nameWrap.appendChild(name);
    if (entry.kind === "mods") {
      const author = document.createElement("div");
      author.className = "row-sub mod-author";
      const cached = entry.mod_id ? modApiCache.get(entry.mod_id) : undefined;
      author.textContent = cached?.author ?? "";
      author.hidden = !cached?.author;
      nameWrap.appendChild(author);
    }
    main.append(tile, nameWrap);
    const fileCell = document.createElement("div");
    const versionEl = document.createElement("div");
    versionEl.className = "row-name";
    versionEl.textContent = entry.version || "—";
    const fileEl = document.createElement("div");
    fileEl.className = "row-file mono";
    fileEl.textContent = entry.name;
    fileCell.append(versionEl, fileEl);

    const actions = document.createElement("div");
    actions.className = "row-actions";

    if (entry.kind === "mods") {
      const toggle = document.createElement("button");
      toggle.type = "button";
      toggle.className = `toggle${entry.enabled ? " on" : ""}`;
      toggle.addEventListener("click", (event) => {
        event.stopPropagation();
        void invoke("set_mod_enabled", { name: entry.name, enabled: !entry.enabled })
          .then(() => loadContent(true))
          .catch(() => undefined);
      });
      const del = document.createElement("button");
      del.type = "button";
      del.className = "icon-btn";
      del.innerHTML = trashSvg;
      del.addEventListener("click", (event) => {
        event.stopPropagation();
        void invoke("delete_mod", { name: entry.name })
          .then(() => loadContent(true))
          .catch(() => undefined);
      });
      actions.append(toggle, del);
    }

    const menu = makeRowMenu(() => {
      void invoke("open_instance_path", { rel: kindFolder[entry.kind] ?? "mods" }).catch(() => undefined);
    });
    const kebab = document.createElement("button");
    kebab.type = "button";
    kebab.className = "kebab-btn";
    kebab.innerHTML = dotsSvg;
    kebab.addEventListener("click", (event) => {
      event.stopPropagation();
      const wasHidden = menu.hidden;
      closeRowMenus();
      menu.hidden = !wasHidden;
    });
    actions.append(kebab, menu);

    row.append(main, fileCell, actions);
    if (entry.mod_id) {
      const cachedInfo = modApiCache.get(entry.mod_id);
      if (cachedInfo) applyModApi(row, cachedInfo);
      main.addEventListener("click", () => {
        const info = modApiCache.get(entry.mod_id);
        const slug = info?.slug || entry.mod_id;
        void invoke("open_url", { url: `https://modrinth.com/project/${slug}` }).catch(() => undefined);
      });
      const authorEl = row.querySelector<HTMLElement>(".mod-author");
      authorEl?.addEventListener("click", (event) => {
        event.stopPropagation();
        const author = modApiCache.get(entry.mod_id)?.author ?? "";
        if (author) {
          void invoke("open_url", { url: `https://modrinth.com/user/${encodeURIComponent(author)}` }).catch(() => undefined);
        }
      });
    }
    list.appendChild(row);
  }
  void enrichMods(filtered);
}

document.querySelector<HTMLInputElement>("#content-search")?.addEventListener("input", () => {
  void loadContent();
});
document.querySelector("#content-refresh")?.addEventListener("click", () => {
  void loadContent();
});
document.querySelector("#content-sort")?.addEventListener("click", (event) => {
  sortDesc = !sortDesc;
  (event.currentTarget as HTMLElement).classList.toggle("active", sortDesc);
  void loadContent();
});
for (const chip of document.querySelectorAll<HTMLButtonElement>("[data-kind]")) {
  chip.addEventListener("click", () => {
    kindFilter = chip.dataset.kind ?? "all";
    for (const b of document.querySelectorAll<HTMLButtonElement>("[data-kind]")) {
      b.classList.toggle("active", b === chip);
    }
    void loadContent();
  });
}

let filesPath = "";

function pluralFiles(n: number): string {
  const word = n === 1 ? "файл" : n >= 2 && n <= 4 ? "файла" : "файлов";
  return `${n} ${word}`;
}

const chevronRightSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>`;
const fileSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/></svg>`;
const checkSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>`;
const minusSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round"><path d="M5 12h14"/></svg>`;

function renderCrumbs() {
  const box = document.querySelector<HTMLElement>("#files-crumbs");
  if (!box) return;
  box.replaceChildren();
  const segments = filesPath ? filesPath.split("/") : [];
  const crumbs: { label: string; path: string }[] = [{ label: "Корень", path: "" }];
  let acc = "";
  for (const seg of segments) {
    acc = acc ? `${acc}/${seg}` : seg;
    crumbs.push({ label: seg, path: acc });
  }
  crumbs.forEach((crumb, index) => {
    if (index > 0) {
      const sep = document.createElement("span");
      sep.className = "crumb-sep";
      sep.textContent = "›";
      box.appendChild(sep);
    }
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `crumb-btn${index === crumbs.length - 1 ? " current" : ""}`;
    btn.textContent = crumb.label;
    btn.addEventListener("click", () => {
      filesPath = crumb.path;
      filesSelected.clear();
      void loadFolders();
    });
    box.appendChild(btn);
  });
}

let filesSelected = new Set<string>();
let filesSortField = "name";
let filesSortDesc = false;
let filesEntriesCache: DirEntryView[] = [];
let createKind: "file" | "directory" = "file";

const gearSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.2 2.2M16.9 16.9l2.2 2.2M19.1 4.9l-2.2 2.2M7.1 16.9l-2.2 2.2"/></svg>`;
const globeSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/></svg>`;
const glassesSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="15" r="4"/><circle cx="18" cy="15" r="4"/><path d="M10 15h4M2 15l1.5-6h17L22 15"/></svg>`;
const bracesSvg = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H7a2 2 0 0 0-2 2v4a2 2 0 0 1-2 2 2 2 0 0 1 2 2v4a2 2 0 0 0 2 2h1"/><path d="M16 21h1a2 2 0 0 0 2-2v-4a2 2 0 0 1 2-2 2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1"/></svg>`;

function folderIcon(name: string): string {
  const key = name.toLowerCase();
  if (key === "config") return gearSvg;
  if (key === "saves" || key === "world" || key === "worlds") return globeSvg;
  if (key === "mods") return cubeSvg;
  if (key === "resourcepacks") return imageSvg;
  if (key === "shaderpacks") return glassesSvg;
  if (key === "datapacks") return bracesSvg;
  return folderSvg;
}

function dateKey(value: string): number {
  const match = value.match(/(\d+)\.(\d+)\.(\d+),\s*(\d+):(\d+)/);
  if (!match) return 0;
  return Number(`${match[3]}${match[2].padStart(2, "0")}${match[1].padStart(2, "0")}${match[4].padStart(2, "0")}${match[5].padStart(2, "0")}`);
}

function updateFilesSelectionUi() {
  const bar = document.querySelector<HTMLElement>("#files-actionbar");
  const count = document.querySelector("#files-selected-count");
  const delBtn = document.querySelector<HTMLButtonElement>("#files-delete-sel");
  if (bar) bar.hidden = filesSelected.size === 0;
  setText(count, `${filesSelected.size} выбрано`);
  const hasMods = [...filesSelected].some((p) => p === "mods" || p.startsWith("mods/"));
  if (delBtn) delBtn.disabled = hasMods;
}

async function loadFolders() {
  const list = document.querySelector<HTMLElement>("#files-list");
  if (!list) return;
  renderCrumbs();
  const entries = await invoke<DirEntryView[]>("list_dir", { rel: filesPath || null }).catch(() => [] as DirEntryView[]);
  filesEntriesCache = entries;
  const query = (document.querySelector<HTMLInputElement>("#files-search")?.value ?? "").toLowerCase();
  let filtered = query ? entries.filter((f) => f.name.toLowerCase().includes(query)) : [...entries];
  const compare = (a: DirEntryView, b: DirEntryView): number => {
    let result = 0;
    if (filesSortField === "size") result = (a.is_dir ? a.items : a.size) - (b.is_dir ? b.items : b.size);
    else if (filesSortField === "created") result = dateKey(a.created) - dateKey(b.created);
    else if (filesSortField === "modified") result = dateKey(a.modified) - dateKey(b.modified);
    else result = a.name.toLowerCase().localeCompare(b.name.toLowerCase());
    return filesSortDesc ? -result : result;
  };
  const dirs = filtered.filter((e) => e.is_dir).sort(compare);
  const files = filtered.filter((e) => !e.is_dir).sort(compare);
  filtered = [...dirs, ...files];

  const selectAll = document.querySelector<HTMLButtonElement>("#files-select-all");
  const visibleRels = filtered.map((e) => (filesPath ? `${filesPath}/${e.name}` : e.name));
  const selectedVisible = visibleRels.filter((r) => filesSelected.has(r)).length;
  if (selectAll) {
    selectAll.className = `check-box files-select-all${visibleRels.length > 0 && selectedVisible === visibleRels.length ? " on" : selectedVisible > 0 ? " partial" : ""}`;
    selectAll.innerHTML = selectedVisible === visibleRels.length && visibleRels.length > 0 ? checkSvg : selectedVisible > 0 ? minusSvg : "";
  }

  list.replaceChildren();
  if (filtered.length === 0) {
    const empty = document.createElement("div");
    empty.className = "list-empty";
    const tile = document.createElement("div");
    tile.className = "tile";
    tile.innerHTML = folderSvg;
    const text = document.createElement("div");
    text.textContent = entries.length === 0 ? "Пусто" : "Ничего не найдено";
    empty.append(tile, text);
    list.appendChild(empty);
    updateFilesSelectionUi();
    return;
  }
  for (const [index, entry] of filtered.entries()) {
    const rel = filesPath ? `${filesPath}/${entry.name}` : entry.name;
    const selected = filesSelected.has(rel);
    const row = document.createElement("div");
    row.className = `file-row2${selected ? " selected" : ""}${entry.is_dir ? " folder" : ""}`;
    row.style.animationDelay = `${Math.min(index, 12) * 25}ms`;

    const check = document.createElement("button");
    check.type = "button";
    check.className = `check-box${selected ? " on" : ""}`;
    check.innerHTML = selected ? checkSvg : "";
    check.addEventListener("click", (event) => {
      event.stopPropagation();
      if (selected) filesSelected.delete(rel);
      else filesSelected.add(rel);
      void loadFolders();
    });

    const icon = document.createElement("span");
    icon.className = "tree-icon";
    icon.innerHTML = entry.is_dir
      ? folderIcon(entry.name)
      : entry.name.endsWith(".jar") || entry.name.endsWith(".zip")
        ? cubeSvg
        : /\.(png|jpg|jpeg|gif|webp)$/i.test(entry.name)
          ? imageSvg
          : /\.json$/i.test(entry.name)
            ? bracesSvg
            : fileSvg;

    const name = document.createElement("span");
    name.className = "row-name trunc";
    name.textContent = entry.name;

    const nameCell = document.createElement("div");
    nameCell.className = "row-main";
    nameCell.append(icon, name);

    const size = document.createElement("span");
    size.className = "files-count";
    size.textContent = entry.is_dir ? pluralFiles(entry.items) : humanSize(entry.size);

    const created = document.createElement("span");
    created.className = "files-modified";
    created.textContent = entry.created || "—";

    const modified = document.createElement("span");
    modified.className = "files-modified";
    modified.textContent = entry.modified || "—";

    const actions = document.createElement("div");
    actions.className = "row-actions";
    if (entry.is_dir) {
      const chev = document.createElement("span");
      chev.className = "file-chevron";
      chev.innerHTML = chevronRightSvg;
      actions.appendChild(chev);
    } else {
      const menu = makeRowMenu(() => {
        void invoke("open_instance_path", { rel: filesPath || null }).catch(() => undefined);
      });
      const kebab = document.createElement("button");
      kebab.type = "button";
      kebab.className = "kebab-btn";
      kebab.innerHTML = dotsSvg;
      kebab.addEventListener("click", (event) => {
        event.stopPropagation();
        const wasHidden = menu.hidden;
        closeRowMenus();
        menu.hidden = !wasHidden;
      });
      actions.append(kebab, menu);
    }

    row.append(check, nameCell, size, created, modified, actions);
    if (entry.is_dir) {
      row.addEventListener("click", () => {
        filesPath = rel;
        filesSelected.clear();
        void loadFolders();
      });
    }
    list.appendChild(row);
  }
  updateFilesSelectionUi();
}

document.querySelector<HTMLInputElement>("#files-search")?.addEventListener("input", () => {
  void loadFolders();
});
document.querySelector("#files-refresh")?.addEventListener("click", (event) => {
  const btn = event.currentTarget as HTMLButtonElement;
  btn.classList.add("spinning");
  window.setTimeout(() => btn.classList.remove("spinning"), 700);
  void loadFolders();
});
document.querySelector("#files-home")?.addEventListener("click", () => {
  filesPath = "";
  filesSelected.clear();
  void loadFolders();
});
document.querySelector("#files-select-all")?.addEventListener("click", () => {
  const rels = filesEntriesCache.map((e) => (filesPath ? `${filesPath}/${e.name}` : e.name));
  const allSelected = rels.length > 0 && rels.every((r) => filesSelected.has(r));
  if (allSelected) {
    for (const rel of rels) filesSelected.delete(rel);
  } else {
    for (const rel of rels) filesSelected.add(rel);
  }
  void loadFolders();
});
for (const sortBtn of document.querySelectorAll<HTMLButtonElement>(".th-sort")) {
  sortBtn.addEventListener("click", () => {
    const field = sortBtn.dataset.sort ?? "name";
    if (filesSortField === field) filesSortDesc = !filesSortDesc;
    else {
      filesSortField = field;
      filesSortDesc = false;
    }
    for (const b of document.querySelectorAll<HTMLButtonElement>(".th-sort")) {
      b.classList.toggle("active", b === sortBtn);
      b.classList.toggle("asc", b === sortBtn && !filesSortDesc);
    }
    void loadFolders();
  });
}
document.querySelector("#files-clear-sel")?.addEventListener("click", () => {
  filesSelected.clear();
  void loadFolders();
});
document.querySelector("#files-delete-sel")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#files-delete-modal");
  const text = document.querySelector("#files-delete-text");
  const names = [...filesSelected].map((p) => p.split("/").pop() ?? p);
  setText(text, names.length > 5 ? `${names.slice(0, 5).join(", ")} и ещё ${names.length - 5}` : names.join(", "));
  if (modal) modal.hidden = false;
});
document.querySelector("#files-delete-cancel")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#files-delete-modal");
  if (modal) modal.hidden = true;
});
document.querySelector("#files-delete-modal")?.addEventListener("click", (event) => {
  if (event.target === event.currentTarget) (event.currentTarget as HTMLElement).hidden = true;
});
document.querySelector("#files-delete-confirm")?.addEventListener("click", async () => {
  const modal = document.querySelector<HTMLElement>("#files-delete-modal");
  if (modal) modal.hidden = true;
  await invoke("delete_entries", { paths: [...filesSelected] }).catch(() => undefined);
  filesSelected.clear();
  void loadFolders();
  void loadContent(true);
});
document.querySelector("#files-upload")?.addEventListener("click", async () => {
  const selected = await openDialog({ directory: false, multiple: true }).catch(() => null);
  if (!selected) return;
  const sources = Array.isArray(selected) ? selected : [selected];
  await invoke("import_files", { sources, relDir: filesPath }).catch(() => undefined);
  void loadFolders();
});
document.querySelector("#files-create-btn")?.addEventListener("click", (event) => {
  event.stopPropagation();
  const menu = document.querySelector<HTMLElement>("#files-create-menu");
  if (menu) menu.hidden = !menu.hidden;
});
document.addEventListener("click", (event) => {
  if (!event.target || !(event.target instanceof Element)) return;
  if (!event.target.closest("#files-upload-split")) {
    const menu = document.querySelector<HTMLElement>("#files-create-menu");
    if (menu) menu.hidden = true;
  }
});
function openCreateModal(kind: "file" | "directory") {
  createKind = kind;
  const menu = document.querySelector<HTMLElement>("#files-create-menu");
  if (menu) menu.hidden = true;
  setText(document.querySelector("#create-title"), kind === "file" ? "Новый файл" : "Новая папка");
  const input = document.querySelector<HTMLInputElement>("#create-name");
  if (input) input.value = "";
  setText(document.querySelector("#create-error"), "");
  const modal = document.querySelector<HTMLElement>("#create-modal");
  if (modal) modal.hidden = false;
  input?.focus();
}
document.querySelector("#create-file-item")?.addEventListener("click", () => openCreateModal("file"));
document.querySelector("#create-dir-item")?.addEventListener("click", () => openCreateModal("directory"));
document.querySelector("#create-cancel")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#create-modal");
  if (modal) modal.hidden = true;
});
document.querySelector("#create-form")?.addEventListener("submit", async (event) => {
  event.preventDefault();
  const input = document.querySelector<HTMLInputElement>("#create-name");
  const name = input?.value.trim() ?? "";
  if (!name) return;
  try {
    await invoke("create_entry", { relDir: filesPath, name, isDir: createKind === "directory" });
    const modal = document.querySelector<HTMLElement>("#create-modal");
    if (modal) modal.hidden = true;
    void loadFolders();
  } catch (e: unknown) {
    const text = String(e);
    setText(document.querySelector("#create-error"), text.includes("already") ? "Уже существует" : text.slice(0, 90));
  }
});
document.querySelector("#set-open-folder")?.addEventListener("click", () => {
  void invoke("open_instance_path", {}).catch(() => undefined);
});
document.querySelector("#pack-open")?.addEventListener("click", () => {
  void invoke("open_instance_path", {}).catch(() => undefined);
});

function logLevel(line: string): string {
  if (/ERROR|FATAL|Exception|Caused by/.test(line)) return "err";
  if (/WARN/.test(line)) return "warn";
  if (/INFO/.test(line)) return "info";
  return "other";
}

function renderLog() {
  const box = document.querySelector<HTMLElement>("#log-lines");
  const panel = document.querySelector<HTMLElement>("#log-view");
  if (!box) return;
  const prevTop = panel?.scrollTop ?? 0;
  const query = (document.querySelector<HTMLInputElement>("#log-search")?.value ?? "").toLowerCase();
  let lines = logLinesCache;
  if (logFilter !== "all") lines = lines.filter((l) => logLevel(l) === logFilter);
  if (query) lines = lines.filter((l) => l.toLowerCase().includes(query));

  setText(document.querySelector("#log-count-err"), String(logLinesCache.filter((l) => logLevel(l) === "err").length));
  setText(document.querySelector("#log-count-warn"), String(logLinesCache.filter((l) => logLevel(l) === "warn").length));

  box.replaceChildren();
  if (lines.length === 0) {
    const state = document.createElement("div");
    state.className = "log-empty-state";
    const tile = document.createElement("div");
    tile.className = "tile";
    tile.innerHTML = scrollSvg;
    const title = document.createElement("div");
    title.textContent = logLinesCache.length === 0 ? "Пусто" : "Ничего не найдено";
    const sub = document.createElement("div");
    sub.textContent = logLinesCache.length === 0 ? "Логи появятся после запуска игры" : "";
    state.append(tile, title, sub);
    box.appendChild(state);
    return;
  }
  for (const line of lines) {
    const div = document.createElement("div");
    const level = logLevel(line);
    div.className = `log-line ${level === "err" ? "err" : level === "warn" ? "warn" : level === "info" ? "info" : /Done \(|started|joined/.test(line) ? "ok" : ""}`;
    const match = line.match(/^\[(\d\d:\d\d:\d\d)\]\s*\[([^\]]+)\]\s*(.*)$/);
    if (match) {
      const time = document.createElement("span");
      time.className = "log-time";
      time.textContent = `[${match[1]}] `;
      const tag = document.createElement("span");
      tag.className = "log-tag";
      tag.textContent = `[${match[2]}] `;
      const rest = document.createElement("span");
      rest.textContent = match[3];
      div.append(time, tag, rest);
    } else {
      div.textContent = line;
    }
    box.appendChild(div);
  }
  if (panel) {
    panel.scrollTop = logStickBottom ? panel.scrollHeight : Math.min(prevTop, panel.scrollHeight);
    if (logStickBottom) {
      requestAnimationFrame(() => {
        panel.scrollTop = panel.scrollHeight;
      });
    }
  }
  updateLogBottomBtn();
}

function updateLogBottomBtn() {
  const btn = document.querySelector<HTMLElement>("#log-to-bottom");
  if (btn) btn.hidden = logStickBottom;
}

async function loadLog() {
  const lines = await invoke<string[]>("get_log_tail", { lines: 300, file: currentLogFile }).catch(() => [] as string[]);
  const sig = lines.join("\n");
  if (sig === logRenderSig) return;
  logRenderSig = sig;
  logLinesCache = lines;
  renderLog();
}

document.querySelector<HTMLElement>("#log-view")?.addEventListener(
  "scroll",
  (event) => {
    const el = event.currentTarget as HTMLElement;
    logStickBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
    updateLogBottomBtn();
  },
  { passive: true },
);

document.querySelector("#log-to-bottom")?.addEventListener("click", () => {
  const panel = document.querySelector<HTMLElement>("#log-view");
  if (!panel) return;
  logStickBottom = true;
  updateLogBottomBtn();
  panel.scrollTo({ top: panel.scrollHeight, behavior: "smooth" });
});

document.querySelector<HTMLInputElement>("#log-search")?.addEventListener("input", renderLog);
interface LogFileView {
  name: string;
  size: number;
  modified_unix: number;
}

async function renderLogFileMenu() {
  const menu = document.querySelector<HTMLElement>("#log-file-menu");
  if (!menu) return;
  menu.replaceChildren();
  const files = await invoke<LogFileView[]>("list_log_files").catch(() => [] as LogFileView[]);
  if (files.length === 0) {
    const empty = document.createElement("div");
    empty.className = "lv-empty";
    empty.textContent = "Файлов логов нет";
    menu.appendChild(empty);
    return;
  }
  for (const file of files) {
    const item = document.createElement("button");
    item.type = "button";
    item.className = "drop-item";
    const name = document.createElement("span");
    name.textContent = file.name;
    const size = document.createElement("span");
    size.className = "lf-size";
    size.textContent = humanSize(file.size);
    item.append(name, size);
    item.addEventListener("click", () => {
      currentLogFile = file.name;
      setText(document.querySelector("#log-file-name"), file.name);
      logRenderSig = "";
      logStickBottom = true;
      menu.hidden = true;
      void loadLog();
    });
    menu.appendChild(item);
  }
}

document.querySelector("#log-file-btn")?.addEventListener("click", () => {
  const menu = document.querySelector<HTMLElement>("#log-file-menu");
  if (!menu) return;
  menu.hidden = !menu.hidden;
  if (!menu.hidden) void renderLogFileMenu();
});
document.addEventListener("click", (event) => {
  const wrap = document.querySelector<HTMLElement>(".log-file-wrap");
  const menu = document.querySelector<HTMLElement>("#log-file-menu");
  if (menu && wrap && !wrap.contains(event.target as Node)) menu.hidden = true;
});
for (const chip of document.querySelectorAll<HTMLButtonElement>("[data-log-filter]")) {
  chip.addEventListener("click", () => {
    logFilter = chip.dataset.logFilter ?? "all";
    for (const b of document.querySelectorAll<HTMLButtonElement>("[data-log-filter]")) {
      b.classList.toggle("active", b === chip);
    }
    renderLog();
  });
}

async function checkVersions(pingVersion: string) {
  const csPing = await invoke<CsPing>("clientsync_ping", { address: currentInstAddress() }).catch(() => null);
  if (csPing?.ok && install.installed) {
    const differs =
      (csPing.pack_version !== "" && csPing.pack_version !== (install.pack_version ?? "")) ||
      (csPing.mc_version !== "" && install.minecraft !== null && csPing.mc_version !== install.minecraft) ||
      (csPing.loader !== "" && install.fabric_loader !== null && csPing.loader.toLowerCase() !== "fabric") ||
      (csPing.loader_version !== "" &&
        install.fabric_loader !== null &&
        !loaderMatches(csPing.loader_version, install.fabric_loader));
    updateAvailable = differs;
    refreshBottom();
    return;
  }
  if (csPing?.ok && !install.installed) {
    refreshBottom();
    return;
  }
  const check = await invoke<VersionCheck>("check_build_versions", {}).catch(() => null);
  if (!check) return;
  if (check.status === "update") updateAvailable = true;
  const serverMc = pingVersion.match(/\d+\.\d+(?:\.\d+)?/)?.[0];
  if (serverMc && check.remote_mc && serverMc !== check.remote_mc && install.installed) {
    updateAvailable = true;
  }
  refreshBottom();
}

async function startDownload() {
  if (downloading || installing) return;
  downloading = true;
  dlDone = 0;
  dlTotal = 0;
  bottomError = "";
  const wrap = document.querySelector<HTMLElement>("#progress-wrap");
  if (wrap) wrap.hidden = false;
  setInstalling(true);
  refreshBottom();
  try {
    await invoke("clientsync_install", {
      address: currentInstAddress(),
      gameDir: instanceDir,
      excludedKeys: [],
      clean: false,
    });
    install = await invoke<InstallState>("get_install_state").catch(() => install);
    updateAvailable = false;
    await loadContent(true);
    await loadFolders();
  } catch (e: unknown) {
    const text = String(e);
    if (text.includes("cancelled")) {
      bottomError = "Установка отменена";
      setBottomSub(bottomError, false);
    } else {
      bottomError = text.slice(0, 90);
      setBottomSub(bottomError, true);
    }
  } finally {
    downloading = false;
    setInstalling(false);
    if (wrap) wrap.hidden = true;
    refreshBottom();
    if (bottomError === "") {
      setBottomSub(install.pack_version ? `Сборка ${install.pack_version}` : "");
    }
  }
}

interface LauncherRelease {
  tag: string;
  published_at: string;
  prerelease: boolean;
  body: string;
  asset_url: string;
  asset_name: string;
  asset_digest: string;
  is_current: boolean;
}

let launcherReleases: LauncherRelease[] = [];
let launcherSelected = -1;

function closeLauncherVersions() {
  const modal = document.querySelector<HTMLElement>("#launcher-versions-modal");
  if (modal) modal.hidden = true;
}

function formatReleaseDate(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  return date.toLocaleDateString("ru-RU", { day: "numeric", month: "long", year: "numeric" });
}

function renderLauncherDetail() {
  const detail = document.querySelector<HTMLElement>("#lv-detail");
  const downloadBtn = document.querySelector<HTMLButtonElement>("#lv-download");
  if (!detail || !downloadBtn) return;
  const release = launcherReleases[launcherSelected];
  detail.replaceChildren();
  if (!release) {
    const empty = document.createElement("div");
    empty.className = "lv-empty";
    empty.textContent = "Выберите версию";
    detail.appendChild(empty);
    downloadBtn.disabled = true;
    downloadBtn.textContent = "Скачать";
    return;
  }
  const title = document.createElement("div");
  title.className = "lv-detail-title";
  const tagSpan = document.createElement("span");
  tagSpan.textContent = release.tag;
  title.appendChild(tagSpan);
  if (release.prerelease) {
    const badge = document.createElement("span");
    badge.className = "lv-badge beta";
    badge.textContent = "Beta";
    title.appendChild(badge);
  }
  if (release.is_current) {
    const badge = document.createElement("span");
    badge.className = "lv-badge";
    badge.textContent = "Текущая";
    title.appendChild(badge);
  }
  const date = document.createElement("span");
  date.className = "lv-date";
  date.textContent = formatReleaseDate(release.published_at);
  title.appendChild(date);
  detail.appendChild(title);

  const body = document.createElement("div");
  body.className = "lv-body-text";
  const lines = (release.body || "Описание отсутствует.").split(/\r?\n/);
  for (const raw of lines) {
    const line = raw.trim();
    if (!line) continue;
    const div = document.createElement("div");
    if (line.startsWith("## ")) {
      div.className = "lv-line heading";
      div.textContent = line.slice(3);
    } else if (line.startsWith("- ") || line.startsWith("* ") || line.startsWith("• ")) {
      div.className = "lv-line bullet";
      div.textContent = line.slice(2);
    } else {
      div.className = "lv-line";
      div.textContent = line;
    }
    body.appendChild(div);
  }
  detail.appendChild(body);

  downloadBtn.disabled = release.is_current || !release.asset_url || installing;
  downloadBtn.textContent = release.is_current ? "Установлено" : `Скачать ${release.tag}`;
}

function renderLauncherList(filter = "") {
  const list = document.querySelector<HTMLElement>("#lv-list");
  if (!list) return;
  list.replaceChildren();
  const query = filter.trim().toLowerCase();
  const visible = launcherReleases
    .map((release, index) => ({ release, index }))
    .filter(({ release }) => !query || release.tag.toLowerCase().includes(query));
  if (visible.length === 0) {
    const empty = document.createElement("div");
    empty.className = "lv-empty";
    empty.textContent = launcherReleases.length === 0 ? "Релизов нет" : "Ничего не найдено";
    list.appendChild(empty);
    return;
  }
  for (const { release, index } of visible) {
    const row = document.createElement("button");
    row.type = "button";
    row.className = `lv-row${index === launcherSelected ? " selected" : ""}`;
    const dot = document.createElement("span");
    dot.className = `lv-dot${release.prerelease ? " beta" : ""}`;
    dot.textContent = release.prerelease ? "B" : release.tag.replace(/^v/i, "").charAt(0).toUpperCase() || "•";
    const tag = document.createElement("span");
    tag.className = "lv-tag";
    tag.textContent = release.tag;
    row.append(dot, tag);
    if (release.is_current) {
      const badge = document.createElement("span");
      badge.className = "lv-badge";
      badge.textContent = "Текущая";
      row.appendChild(badge);
    } else if (release.prerelease) {
      const badge = document.createElement("span");
      badge.className = "lv-badge beta";
      badge.textContent = "Beta";
      row.appendChild(badge);
    }
    row.addEventListener("pointerdown", () => {
      launcherSelected = index;
      renderLauncherList(document.querySelector<HTMLInputElement>("#lv-search")?.value ?? "");
      renderLauncherDetail();
    });
    list.appendChild(row);
  }
}

async function openLauncherVersions() {
  const modal = document.querySelector<HTMLElement>("#launcher-versions-modal");
  if (!modal) return;
  modal.hidden = false;
  const list = document.querySelector<HTMLElement>("#lv-list");
  if (list && launcherReleases.length === 0) {
    list.replaceChildren();
    const loading = document.createElement("div");
    loading.className = "lv-empty";
    loading.textContent = "Загрузка…";
    list.appendChild(loading);
  }
  try {
    launcherReleases = await invoke<LauncherRelease[]>("list_launcher_releases");
    if (launcherSelected < 0 || launcherSelected >= launcherReleases.length) {
      launcherSelected = launcherReleases.findIndex((r) => r.is_current);
      if (launcherSelected < 0) launcherSelected = launcherReleases.length > 0 ? 0 : -1;
    }
    renderLauncherList(document.querySelector<HTMLInputElement>("#lv-search")?.value ?? "");
    renderLauncherDetail();
  } catch (e: unknown) {
    if (list) {
      list.replaceChildren();
      const error = document.createElement("div");
      error.className = "lv-empty";
      error.textContent = `Не удалось загрузить версии: ${String(e).slice(0, 80)}`;
      list.appendChild(error);
    }
  }
}

document.querySelector("#home-check-update")?.addEventListener("click", () => {
  void openLauncherVersions();
});
document.querySelector("#home-version")?.addEventListener("click", () => {
  void openLauncherVersions();
});
document.querySelector("#lv-close")?.addEventListener("click", closeLauncherVersions);
document.querySelector("#lv-cancel")?.addEventListener("click", closeLauncherVersions);
document.querySelector("#launcher-versions-modal")?.addEventListener("click", (event) => {
  if (event.target === event.currentTarget) closeLauncherVersions();
});
document.querySelector<HTMLInputElement>("#lv-search")?.addEventListener("input", (event) => {
  renderLauncherList((event.currentTarget as HTMLInputElement).value);
});
async function downloadLauncherUpdate(assetUrl: string, assetName: string, assetDigest: string) {
  if (installing) return;
  setInstalling(true);
  setText(document.querySelector("#dl-title"), "Обновление лаунчера");
  bottomError = "";
  try {
    const downloaded = await invoke<string>("download_launcher_update", {
      assetUrl,
      assetName,
      assetDigest,
    });
    if (!downloaded) {
      setBottomSub("Лаунчер актуален");
      return;
    }
    setBottomSub("Обновление установлено");
    window.setTimeout(() => {
      void invoke("force_close_app").catch(() => undefined);
    }, 1500);
  } catch (e: unknown) {
    setBottomSub(`Обновление недоступно: ${String(e).slice(0, 60)}`, true);
  } finally {
    setInstalling(false);
  }
}

document.querySelector("#lv-download")?.addEventListener("click", async () => {
  const release = launcherReleases[launcherSelected];
  if (!release || release.is_current || !release.asset_url) return;
  closeLauncherVersions();
  await downloadLauncherUpdate(release.asset_url, release.asset_name, release.asset_digest);
});

interface PendingLauncherUpdate {
  latest: string;
  asset_url: string;
  asset_name: string;
  asset_digest: string;
}

let pendingLauncherUpdate: PendingLauncherUpdate | null = null;

async function checkLauncherUpdateOnBoot() {
  try {
    const check = await invoke<PendingLauncherUpdate & { available: boolean }>("check_launcher_update");
    if (!check.available) return;
    pendingLauncherUpdate = check;
    setText(
      document.querySelector("#update-modal-text"),
      `Доступна новая версия лаунчера ${check.latest}. Скачать и заменить текущий exe?`,
    );
    const modal = document.querySelector<HTMLElement>("#update-modal");
    if (modal) modal.hidden = false;
  } catch {
    pendingLauncherUpdate = null;
  }
}

document.querySelector("#update-later")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#update-modal");
  if (modal) modal.hidden = true;
});
document.querySelector("#update-now")?.addEventListener("click", async () => {
  const modal = document.querySelector<HTMLElement>("#update-modal");
  if (modal) modal.hidden = true;
  if (!pendingLauncherUpdate) return;
  await downloadLauncherUpdate(pendingLauncherUpdate.asset_url, pendingLauncherUpdate.asset_name, pendingLauncherUpdate.asset_digest);
});
document.querySelector("#update-modal")?.addEventListener("click", (event) => {
  if (event.target === event.currentTarget) {
    (event.currentTarget as HTMLElement).hidden = true;
  }
});

document.querySelector("#repair-version")?.addEventListener("click", async () => {
  if (installing) return;
  setInstalling(true);
  bottomError = "";
  try {
    setText(document.querySelector("#dl-title"), "Установка игры");
    await invoke("repair_version");
    install = await invoke<InstallState>("get_install_state").catch(() => install);
    updateAvailable = false;
    await loadContent(true);
    await loadFolders();
    refreshBottom();
  } catch (e: unknown) {
    const text = String(e);
    if (!text.includes("cancelled")) setBottomSub(text.slice(0, 90), true);
  } finally {
    setInstalling(false);
  }
});

document.querySelector("#play")?.addEventListener("click", async () => {
  if (downloading || installing) return;
  if (gameRunning) {
    await invoke("stop_game").catch(() => undefined);
    gameRunning = false;
    refreshBottom();
    return;
  }
  if (!activeAccount) {
    showPage("account");
    return;
  }
  if (!install.installed || updateAvailable) {
    void startDownload();
    return;
  }
  setInstalling(true);
  setText(document.querySelector("#dl-title"), "Загрузка Java 25");
  try {
    await invoke("launch_game", {
      nickname: activeAccount.name,
      uuid: activeAccount.uuid,
      ramMb,
      javaArgs: localStorage.getItem("errnicraft.javaArgs") ?? "",
      server: "d6.rustix.me:26529",
    });
    gameRunning = true;
    bottomError = "";
    refreshBottom();
  } catch (e: unknown) {
    setBottomSub(String(e).slice(0, 90), true);
  } finally {
    setInstalling(false);
    refreshBottom();
  }
});

document.querySelector("#download-btn")?.addEventListener("click", (event) => {
  event.stopPropagation();
  const panel = document.querySelector<HTMLElement>("#dl-panel");
  if (panel) panel.hidden = !panel.hidden;
});
document.querySelector("#dl-close-panel")?.addEventListener("click", () => {
  const panel = document.querySelector<HTMLElement>("#dl-panel");
  if (panel) panel.hidden = true;
});
document.querySelector("#dl-cancel")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#cancel-modal");
  if (modal) modal.hidden = false;
});
document.querySelector("#inst-cancel")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#cancel-modal");
  if (modal) modal.hidden = false;
});
document.querySelector("#cancel-no")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#cancel-modal");
  if (modal) modal.hidden = true;
});
document.querySelector("#cancel-modal")?.addEventListener("click", (event) => {
  if (event.target === event.currentTarget) {
    (event.currentTarget as HTMLElement).hidden = true;
  }
});
document.querySelector("#cancel-confirm")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#cancel-modal");
  if (modal) modal.hidden = true;
  void invoke("clientsync_cancel_install").catch(() => undefined);
});

document.querySelector("#close-cancel")?.addEventListener("click", () => {
  const modal = document.querySelector<HTMLElement>("#close-modal");
  if (modal) modal.hidden = true;
});
document.querySelector("#close-confirm-btn")?.addEventListener("click", async () => {
  await invoke("clientsync_cancel_install").catch(() => undefined);
  await invoke("force_close_app").catch(() => undefined);
});
document.querySelector("#weak-close")?.addEventListener("click", () => {
  void invoke("force_close_app").catch(() => undefined);
});
document.querySelector("#close-modal")?.addEventListener("click", (event) => {
  if (event.target === event.currentTarget) {
    (event.currentTarget as HTMLElement).hidden = true;
  }
});

initInstaller({
  getInstanceDir: () => instanceDir,
  isInstalling: () => installing,
  setInstalling,
  onInstalledToInstance: async () => {
    install = await invoke<InstallState>("get_install_state").catch(() => install);
    updateAvailable = false;
    await loadContent(true);
    await loadFolders();
    refreshBottom();
  },
  goHome: () => showPage("home"),
});

function renderOnline(ping: ServerStatus | null) {
  const nicks = document.querySelector<HTMLElement>("#online-nicks");
  const more = document.querySelector<HTMLElement>("#online-more");
  const dot = document.querySelector("#home-dot");
  dot?.classList.toggle("on", !!ping?.online);
  if (!nicks || !more) return;
  nicks.replaceChildren();
  more.hidden = true;
  more.textContent = "";
  const emptyRow = (text: string) => {
    const el = document.createElement("div");
    el.className = "online-empty";
    el.textContent = text;
    nicks.appendChild(el);
  };
  if (!ping?.online) {
    setText(document.querySelector("#home-server-text"), "Недоступен");
    emptyRow("Недоступен");
    return;
  }
  setText(document.querySelector("#home-server-text"), `Онлайн ${ping.players_online}/${ping.players_max}`);
  const names = ping.players ?? [];
  if (names.length === 0) {
    emptyRow(ping.players_online > 0 ? "Имена игроков скрыты сервером" : "Никто не онлайн");
    return;
  }
  const limit = 60;
  for (const name of names.slice(0, limit)) {
    const row = document.createElement("div");
    row.className = "online-nick";
    const avatar = document.createElement("img");
    avatar.className = "online-avatar";
    avatar.alt = "";
    avatar.draggable = false;
    avatar.src = `https://minotar.net/helm/${encodeURIComponent(name)}/28.png`;
    avatar.addEventListener("error", () => avatar.remove());
    const label = document.createElement("span");
    label.textContent = name;
    row.append(avatar, label);
    nicks.appendChild(row);
  }
  if (names.length > limit) {
    more.hidden = false;
    more.textContent = `+ ещё ${names.length - limit}`;
  }
}

{
  const card = document.querySelector<HTMLElement>("#online-card");
  if (card && localStorage.getItem("errnicraft.onlineCollapsed") === "1") card.classList.add("collapsed");
  document.querySelector("#online-toggle")?.addEventListener("click", () => {
    const current = document.querySelector<HTMLElement>("#online-card");
    if (!current) return;
    current.classList.toggle("collapsed");
    localStorage.setItem("errnicraft.onlineCollapsed", current.classList.contains("collapsed") ? "1" : "0");
  });
}

async function boot() {
  try {
    await listen<SyncProgress>("sync-progress", (event) => {
      dlDone = event.payload.done;
      dlTotal = event.payload.total;
      const bytesDone = event.payload.bytes_done ?? 0;
      const bytesTotal = event.payload.bytes_total ?? 0;
      const pct = bytesTotal > 0 ? Math.round((bytesDone / bytesTotal) * 100) : dlTotal > 0 ? Math.round((dlDone / dlTotal) * 100) : 0;
      const now = Date.now();
      if (dlLastBytes >= 0 && bytesDone > dlLastBytes && dlLastTime > 0) {
        const dt = (now - dlLastTime) / 1000;
        if (dt > 0.15) {
          const instant = (bytesDone - dlLastBytes) / dt;
          dlSpeed = dlSpeed * 0.6 + instant * 0.4;
        }
      }
      dlLastBytes = bytesDone;
      dlLastTime = now;
      setText(document.querySelector("#dl-pct"), `${pct}%`);
      if (event.payload.stage) {
        const stageText =
          event.payload.stage === "mods"
            ? "Установка сборки"
            : event.payload.stage === "loader"
              ? "Установка Fabric Loader"
              : event.payload.stage === "launcher"
                ? "Обновление лаунчера"
                : event.payload.stage === "prepare"
                  ? "Подготовка"
                  : "Установка игры";
        setText(document.querySelector("#dl-title"), stageText);
      }
      setText(document.querySelector("#dl-speed"), dlSpeed > 0 ? `${humanSize(Math.round(dlSpeed))}/s` : "—");
      setText(document.querySelector("#dl-path"), event.payload.path);
      const dlFill = document.querySelector<HTMLElement>("#dl-fill");
      if (dlFill) dlFill.style.width = `${pct}%`;
      const fill = document.querySelector<HTMLElement>("#progress-fill");
      if (fill) fill.style.width = `${pct}%`;
      setText(document.querySelector("#progress-text"), `${pct}%`);
      setText(document.querySelector("#progress-path"), event.payload.path);
      const bottomFill = document.querySelector<HTMLElement>("#bottom-progress-fill");
      if (bottomFill) bottomFill.style.width = `${pct}%`;
      if (installing && !bottomError && event.payload.path) {
        setBottomSub(event.payload.path);
      }
      const bottomBar = document.querySelector<HTMLElement>("#bottom-progress");
      if (bottomBar) bottomBar.style.setProperty("--pct", `${pct}%`);
      setText(document.querySelector("#bottom-progress-text"), `${pct}%`);
      setText(document.querySelector("#bottom-progress-text-over"), `${pct}%`);
      for (const id of ["#bottom-progress-text", "#bottom-progress-text-over"]) {
        const textEl = document.querySelector<HTMLElement>(id);
        if (textEl) textEl.style.opacity = "1";
      }
      onInstallProgress(event.payload, pct);
      refreshBottom();
    });
  } catch {
    undefined;
  }
  try {
    await listen<{ step: string }>("install-step", (event) => {
      const order = ["game", "loader", "mods"];
      const ids: Record<string, string> = {
        game: "#inst-step-game",
        loader: "#inst-step-loader",
        mods: "#inst-step-download",
      };
      const currentIndex = order.indexOf(event.payload.step);
      for (const [index, stepName] of order.entries()) {
        const el = document.querySelector(ids[stepName]);
        if (!el) continue;
        el.classList.toggle("done", index < currentIndex);
        el.classList.toggle("active", index === currentIndex);
      }
      document.querySelector("#inst-step-current")?.classList.toggle("active", event.payload.step === "mods");
      const stageLabel = event.payload.step === "game" ? "Установка игры" : event.payload.step === "loader" ? "Установка Fabric Loader" : event.payload.step === "prepare" ? "Подготовка" : "Установка сборки";
      const dlTitle = document.querySelector("#dl-panel .dl-head span");
      if (dlTitle) dlTitle.textContent = stageLabel;
    });
    await listen("game-exit", () => {
      gameRunning = false;
      refreshBottom();
    });
  } catch {
    undefined;
  }
  try {
    await listen("close-confirm-requested", () => {
      const modal = document.querySelector<HTMLElement>("#close-modal");
      if (modal) modal.hidden = false;
    });
  } catch {
    undefined;
  }
  try {
    await listen("log-changed", () => {
      const logsPage = document.querySelector<HTMLElement>(".page[data-page='logs']");
      if (logsPage?.classList.contains("active")) void loadLog();
    });
    void invoke("start_log_watcher").catch(() => undefined);
  } catch {
    undefined;
  }

  const info = await invoke<AppInfo>("app_info").catch(() => null);
  if (info) {
    instanceDir = info.instance_dir;
    setText(document.querySelector("#set-instance-path"), info.instance_dir);
    if (info.version) setText(document.querySelector("#home-version"), `v${info.version}`);
  }

  const accountsPromise = renderAccounts();
  void accountsPromise.then(() => {
    accountsLoaded = true;
    refreshBottom();
  });
  const contentPromise = loadContent();
  const foldersPromise = loadFolders();
  const logPromise = loadLog();
  const javaPromise = invoke<string | null>("find_java").catch(() => null);
  const hardwarePromise = invoke<{ ram_mb: number; cores: number }>("get_hardware_info").catch(() => ({ ram_mb: 0, cores: 0 }));
  const installPromise = invoke<InstallState>("get_install_state")
    .then((state) => {
      install = state;
      installLoaded = true;
      refreshBottom();
    })
    .catch(() => {
      installLoaded = true;
      refreshBottom();
    });

  await Promise.allSettled([accountsPromise, installPromise]);
  bootReady = true;
  refreshBottom();
  void checkLauncherUpdateOnBoot();

  let ping: ServerStatus | null = null;
  for (let attempt = 0; attempt < 2; attempt += 1) {
    ping = await invoke<ServerStatus>("ping_server", {
      host: "d6.rustix.me",
      port: 26529,
    }).catch(() => null);
    if (ping?.online) break;
    if (attempt === 0) await new Promise((resolve) => window.setTimeout(resolve, 800));
  }

  renderOnline(ping);
  const applyPingStats = (p: ServerStatus | null) => {
    if (p?.online) {
      setText(document.querySelector("#stat-server"), "ERRNICRAFT");
      setText(document.querySelector("#stat-server-note"), `d6.rustix.me:26529 · ${p.latency_ms} мс`);
      setText(document.querySelector("#stat-players"), `${p.players_online} / ${p.players_max}`);
      setText(document.querySelector("#stat-ping"), `${p.latency_ms} мс`);
      setText(document.querySelector("#stat-version"), p.version ? `Версия ${p.version}` : "Версия —");
      const fillEl = document.querySelector<HTMLElement>("#players-fill");
      if (fillEl) fillEl.style.width = p.players_max > 0 ? `${Math.round((p.players_online / p.players_max) * 100)}%` : "0%";
    } else {
      setText(document.querySelector("#stat-server"), "Недоступен");
      setText(document.querySelector("#stat-server-note"), "пинг не прошёл");
      setText(document.querySelector("#stat-players"), "—");
      setText(document.querySelector("#stat-ping"), "—");
      setText(document.querySelector("#stat-version"), "Версия —");
    }
  };
  applyPingStats(ping);
  window.setInterval(async () => {
    const next = await invoke<ServerStatus>("ping_server", { host: "d6.rustix.me", port: 26529 }).catch(() => null);
    renderOnline(next);
    applyPingStats(next);
  }, 30000);
  if (ping?.online) {
    setText(document.querySelector("#stat-server"), "ERRNICRAFT");
    setText(document.querySelector("#stat-server-note"), `d6.rustix.me:26529 · ${ping.latency_ms} мс`);
    setText(document.querySelector("#stat-players"), `${ping.players_online} / ${ping.players_max}`);
    setText(document.querySelector("#stat-ping"), `${ping.latency_ms} мс`);
    setText(document.querySelector("#stat-version"), ping.version ? `Версия ${ping.version}` : "Версия —");
    const fill = document.querySelector<HTMLElement>("#players-fill");
    if (fill) fill.style.width = ping.players_max > 0 ? `${Math.round((ping.players_online / ping.players_max) * 100)}%` : "0%";
  } else {
    setText(document.querySelector("#home-server-text"), "Недоступен");
    setText(document.querySelector("#stat-server"), "Недоступен");
    setText(document.querySelector("#stat-server-note"), "пинг не прошёл");
    setText(document.querySelector("#stat-players"), "—");
    setText(document.querySelector("#stat-ping"), "—");
    setText(document.querySelector("#stat-version"), "Версия —");
  }

  await installPromise;
  void checkVersions(ping?.version ?? "");

  let weakRam = false;
  {
    const hardware = await hardwarePromise;
    const totalMb = hardware.ram_mb;
    if (totalMb > 0) {
      ramMaxMb = Math.max(RAM_MIN_MB, Math.floor(totalMb / RAM_STEP_MB) * RAM_STEP_MB);
    }
    if (!localStorage.getItem("errnicraft.ramMb")) {
      ramMb = totalMb >= 10240 ? 7680 : totalMb >= 8192 ? 6144 : RAM_MIN_MB;
      localStorage.setItem("errnicraft.ramMb", String(ramMb));
    } else if (ramMb < RAM_MIN_MB) {
      ramMb = RAM_MIN_MB;
      localStorage.setItem("errnicraft.ramMb", String(ramMb));
    }
    weakRam = totalMb > 0 && (totalMb < 6144 || (hardware.cores > 0 && hardware.cores < 4));
    if (weakRam) {
      const warn = document.querySelector<HTMLElement>("#ram-warn");
      if (warn) warn.hidden = false;
      setText(
        document.querySelector("#weak-specs"),
        `RAM ${formatRam(totalMb)} · ядер: ${hardware.cores || "—"}`,
      );
      const weakModal = document.querySelector<HTMLElement>("#weak-modal");
      if (weakModal) weakModal.hidden = false;
    }
  }
  syncRamUi();
  void refreshJavaSection();

  const javaPath = await javaPromise;
  setText(document.querySelector("#set-java-path"), javaPath ?? "Не найдена");

  await Promise.allSettled([accountsPromise, contentPromise, foldersPromise, logPromise]);
  bootReady = true;
  refreshBottom();
  if (weakRam) setBottomSub("Мало оперативной памяти: нужно минимум 6 ГБ", true);

  const active = document.querySelector<HTMLButtonElement>(".rail-btn.active");
  if (active) moveIndicator(active);
}

refreshBottom();
{
  const initialBtn = document.querySelector<HTMLButtonElement>(".rail-btn.active");
  if (initialBtn) {
    moveIndicator(initialBtn);
    requestAnimationFrame(() => moveIndicator(initialBtn));
    window.addEventListener("load", () => moveIndicator(initialBtn));
    window.addEventListener("resize", () => moveIndicator(initialBtn));
  }
}

void boot();
