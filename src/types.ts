export interface AppInfo {
  version: string;
  instance_dir: string;
}

export interface ServerStatus {
  online: boolean;
  players_online: number;
  players_max: number;
  players: string[];
  version: string;
  latency_ms: number;
}

export interface Account {
  id: string;
  name: string;
  kind: string;
  uuid: string;
  active: boolean;
  pinned: boolean;
}

export interface InstallState {
  installed: boolean;
  pack_version: string | null;
  minecraft: string | null;
  fabric_loader: string | null;
  fabric_api: string | null;
}

export interface VersionCheck {
  status: string;
  local_pack: string | null;
  remote_pack: string | null;
  local_mc: string | null;
  remote_mc: string | null;
  local_loader: string | null;
  remote_loader: string | null;
}

export interface JavaInstallation {
  path: string;
  label: string;
  version: string;
}

export interface FolderInfo {
  name: string;
  files: number;
  modified: string;
}

export interface DirEntryView {
  name: string;
  is_dir: boolean;
  size: number;
  modified: string;
  created: string;
  items: number;
}

export interface ContentEntry {
  name: string;
  kind: string;
  enabled: boolean;
  mod_id: string;
  version: string;
  display_name: string;
  icon_data: string | null;
}

export interface SyncProgress {
  done: number;
  total: number;
  path: string;
  bytes_done?: number;
  bytes_total?: number;
  stage?: string;
}

export interface CsPing {
  ok: boolean;
  mc_version: string;
  loader: string;
  loader_version: string;
  pack_version: string;
  host: string;
  port: number;
}

export interface CsDiffEntry {
  key: string;
  label: string;
  folder: string;
  category: string;
  typ: string;
  size: number;
  path: string;
}

export interface CsDiff {
  entries: CsDiffEntry[];
  required_bytes: number;
  free_bytes: number;
}
