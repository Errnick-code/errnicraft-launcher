import type { Account } from "./types";

export function humanSize(bytes: number): string {
  if (bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  const unit = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** unit).toFixed(1)} ${units[unit]}`;
}

export function kindLabel(account: Account): string {
  return account.kind === "microsoft" ? "Microsoft" : "Офлайн";
}

export function loaderMatches(requirement: string, actual: string): boolean {
  const req = requirement.trim();
  if (!req) return true;
  if (!actual) return false;
  let op = "=";
  let version = req;
  for (const prefix of [">=", "<=", ">", "<", "="]) {
    if (req.startsWith(prefix)) {
      op = prefix;
      version = req.slice(prefix.length).trim();
      break;
    }
  }
  const segments = (v: string) =>
    v
      .split(/[+-]/)[0]
      .split(".")
      .map((part) => Number(part.replaceAll(/\D/g, "")) || 0);
  const a = segments(actual);
  const b = segments(version);
  let cmp = 0;
  for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
    const diff = (a[i] ?? 0) - (b[i] ?? 0);
    if (diff !== 0) {
      cmp = diff;
      break;
    }
  }
  if (op === ">=") return cmp >= 0;
  if (op === "<=") return cmp <= 0;
  if (op === ">") return cmp > 0;
  if (op === "<") return cmp < 0;
  return cmp === 0;
}

export function makeAvatar(account: Account, big: boolean): HTMLImageElement {
  const img = document.createElement("img");
  img.className = big ? "active-avatar" : "avatar-3d";
  img.alt = "";
  img.draggable = false;
  const undashed = account.uuid.replaceAll("-", "");
  const bust = `https://visage.surgeplay.com/bust/${big ? "128" : "64"}/${undashed}`;
  const helm = `https://minotar.net/helm/${encodeURIComponent(account.name)}/${big ? "96" : "48"}.png`;
  let stage = 0;
  img.src = bust;
  img.addEventListener("error", () => {
    stage += 1;
    if (stage === 1) {
      img.src = helm;
    } else {
      img.remove();
    }
  });
  return img;
}
