export interface Host {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  protocol: "ssh" | "ftp" | "ftps" | string;
  authMethod: "password" | "key" | string;
  hasPassword: boolean;
  keyPath: string | null;
  jumpIds: string[];
  group: string;
  tags: string[];
  favorite: boolean;
  lastUsedAt: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface FileEntry {
  name: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  mtime: number | null;
  permissions: number | null;
}

export interface Listing {
  path: string;
  entries: FileEntry[];
}

export interface FileText {
  path: string;
  content: string;
  size: number;
  mtime: number | null;
  encoding: "utf-8" | "utf-16le" | "utf-16be" | "gbk" | string;
  bom: boolean;
  lineEnding: "lf" | "crlf" | "cr" | string;
}

export function encodingLabel(encoding: string): string {
  switch (encoding) {
    case "utf-16le":
      return "UTF-16 LE";
    case "utf-16be":
      return "UTF-16 BE";
    case "gbk":
      return "GBK";
    default:
      return "UTF-8";
  }
}

export function lineEndingLabel(lineEnding: string): string {
  switch (lineEnding) {
    case "crlf":
      return "CRLF";
    case "cr":
      return "CR";
    default:
      return "LF";
  }
}

export interface FileStat {
  path: string;
  size: number;
  mtime: number | null;
}

export interface HostKeyInfo {
  host: string;
  port: number;
  keyType: string;
  fingerprint: string;
  oldFingerprint: string | null;
  newFingerprint: string | null;
}

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) {
    return String((e as { message: unknown }).message);
  }
  return String(e);
}

export function hostKeyFromError(e: unknown): HostKeyInfo | null {
  const msg = errorText(e);
  const prefix = "HOST_KEY_CHANGED:";
  if (!msg.startsWith(prefix)) return null;
  try {
    return JSON.parse(msg.slice(prefix.length)) as HostKeyInfo;
  } catch {
    return null;
  }
}

export function joinRemote(dir: string, name: string): string {
  if (!dir || dir === "/") return "/" + name;
  return dir.replace(/\/+$/, "") + "/" + name;
}

export function parentRemote(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  if (!trimmed || trimmed === "/") return "/";
  const idx = trimmed.lastIndexOf("/");
  if (idx <= 0) return "/";
  return trimmed.slice(0, idx);
}

export function formatSize(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(1)} GB`;
}

const LANGUAGE_BY_EXT: Record<string, string> = {
  ts: "typescript",
  tsx: "tsx",
  js: "javascript",
  jsx: "jsx",
  mjs: "javascript",
  cjs: "javascript",
  rs: "rust",
  py: "python",
  go: "go",
  json: "json",
  md: "markdown",
  markdown: "markdown",
  yml: "yaml",
  yaml: "yaml",
  toml: "toml",
  sh: "bash",
  bash: "bash",
  zsh: "bash",
  css: "css",
  scss: "scss",
  html: "html",
  htm: "html",
  xml: "xml",
  sql: "sql",
  c: "c",
  h: "c",
  cpp: "cpp",
  cc: "cpp",
  hpp: "cpp",
  java: "java",
  kt: "kotlin",
  rb: "ruby",
  php: "php",
  lua: "lua",
  swift: "swift",
  dockerfile: "dockerfile",
  makefile: "makefile",
  ini: "ini",
  conf: "ini",
  txt: "text",
};

export function languageFor(path: string): string {
  const base = path.split("/").pop() ?? path;
  const lower = base.toLowerCase();
  if (lower === "dockerfile") return "dockerfile";
  if (lower === "makefile") return "makefile";
  const dot = lower.lastIndexOf(".");
  if (dot < 0) return "text";
  return LANGUAGE_BY_EXT[lower.slice(dot + 1)] ?? "text";
}

export const LOCAL_HOST_ID = "__local__";

export function makeLocalHost(): Host {
  return {
    id: LOCAL_HOST_ID,
    name: "本机终端",
    host: "localhost",
    port: 0,
    username: "",
    protocol: "ssh",
    authMethod: "local",
    hasPassword: false,
    keyPath: null,
    jumpIds: [],
    group: "",
    tags: [],
    favorite: false,
    lastUsedAt: null,
    createdAt: 0,
    updatedAt: 0,
  };
}

export interface PortForward {
  id: string;
  hostId: string;
  kind: "local" | "remote" | "dynamic";
  bindHost: string;
  bindPort: number;
  targetHost: string | null;
  targetPort: number | null;
  autoStart: boolean;
  createdAt: number;
  updatedAt: number;
}

export type TransferStatus =
  | "queued"
  | "running"
  | "paused"
  | "done"
  | "error"
  | "cancelled"
  | "skipped";

export interface TransferJob {
  id: string;
  backend: "sftp" | "ftp" | "local" | string;
  hostId: string;
  direction: "upload" | "download" | string;
  name: string;
  localPath: string;
  remotePath: string;
  conflict: string;
  status: TransferStatus;
  transferred: number;
  total: number;
  error: string;
  startedAt: number;
  finishedAt: number;
  ephemeral: boolean;
}

export function transferStatusLabel(status: TransferStatus): string {
  switch (status) {
    case "queued":
      return "等待中";
    case "running":
      return "传输中";
    case "paused":
      return "已暂停";
    case "done":
      return "已完成";
    case "error":
      return "失败";
    case "cancelled":
      return "已取消";
    case "skipped":
      return "已跳过";
    default:
      return status;
  }
}
