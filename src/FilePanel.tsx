import { computed, effect, signal, Scroll, Text, View } from "nsh";
import { Picker } from "nsh";
import type { PickedFile } from "nsh";
import { pickSavePath } from "nsh/desktop";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import type { FileEntry, Listing } from "./model";
import { errorText, formatSize, joinRemote, parentRemote } from "./model";
import { colors, dangerButtonStyle, inputStyle, monoFont, secondaryButtonStyle } from "./theme";

export type FileBackend = "sftp" | "ftp" | "local";

const PICK_MAX_BYTES = 64 * 1024 * 1024;

/** Rejects names that would escape the current directory or form a subpath. */
export function invalidEntryName(name: string): string {
  if (name === "." || name === "..") return "名称不能是 . 或 ..";
  if (name.includes("/") || name.includes("\\")) return "名称不能包含 / 或 \\";
  if (name.includes("\0")) return "名称包含无效字符";
  return "";
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

/**
 * File browser shared by the SSH/local workspace and the FTP workspace.
 * Supports upload (button + drag/drop), download, rename, delete and new file.
 */
export function FilePanel(props: {
  hostId: string;
  backend: FileBackend;
  cwd?: () => string | null;
  width?: number;
  testPrefix?: string;
  onOpenFile: (path: string) => void;
  onRenamed?: (from: string, to: string) => void;
  onDeleted?: (path: string) => void;
}) {
  const prefix = props.testPrefix ?? "file";
  const tid = (name: string) => `${prefix}-${name}`;

  const path = signal("");
  const entries = signal<FileEntry[]>([]);
  const query = signal("");
  const loading = signal(false);
  const error = signal("");
  const notice = signal("");
  const busy = signal(false);
  const dragOver = signal(false);

  const newDirOpen = signal(false);
  const newDirName = signal("");
  const newFileOpen = signal(false);
  const newFileName = signal("");

  const actionEntry = signal<FileEntry | null>(null);
  const renameEntry = signal<FileEntry | null>(null);
  const renameName = signal("");
  const deleteEntry = signal<FileEntry | null>(null);
  const permEntry = signal<FileEntry | null>(null);
  const permMode = signal("");

  let requestSeq = 0;
  let lastRequested: string | null = null;

  const listCall = (target: string) => {
    switch (props.backend) {
      case "local":
        return Ferry.localList(target);
      case "ftp":
        return Ferry.ftpList(props.hostId, target);
      default:
        return Ferry.sftpList(props.hostId, target);
    }
  };

  const load = async (target: string, force = false) => {
    const key = target || "";
    if (!force && lastRequested === key) return;
    lastRequested = key;
    const seq = ++requestSeq;
    loading.set(true);
    error.set("");
    try {
      const raw = await listCall(target);
      if (seq !== requestSeq) return;
      const listing = JSON.parse(raw) as Listing;
      if (listing.path !== path()) query.set("");
      path.set(listing.path);
      entries.set(listing.entries);
      lastRequested = listing.path;
    } catch (e) {
      if (seq !== requestSeq) return;
      // Allow a later cwd change (or the cwd effect) to retry this path.
      if (!force && lastRequested === key) lastRequested = null;
      error.set(errorText(e));
    } finally {
      if (seq === requestSeq) loading.set(false);
    }
  };

  void load("");
  effect(() => {
    const cwd = props.cwd?.();
    if (cwd) void load(cwd);
  });

  const refresh = () => void load(path() || "", true);
  const goUp = () => {
    if (path()) void load(parentRemote(path()), true);
  };

  const filtered = computed(() => {
    const q = query().trim().toLowerCase();
    const list = entries();
    if (!q) return list;
    return list.filter((entry) => entry.name.toLowerCase().includes(q));
  });

  const openEntry = (entry: FileEntry) => {
    if (entry.isDir) {
      void load(joinRemote(path(), entry.name), true);
    } else {
      props.onOpenFile(joinRemote(path(), entry.name));
    }
  };

  const mkdirCall = (dir: string) => {
    switch (props.backend) {
      case "local":
        return Ferry.localMkdir(dir);
      case "ftp":
        return Ferry.ftpMkdir(props.hostId, dir);
      default:
        return Ferry.sftpMkdir(props.hostId, dir);
    }
  };

  const writeCall = (
    file: string,
    content: string,
    mtime: number | null,
    size: number | null,
    options: string | null = null,
  ) => {
    switch (props.backend) {
      case "local":
        return Ferry.localWrite(file, content, mtime, size, options);
      case "ftp":
        return Ferry.ftpWrite(props.hostId, file, content, mtime, size, options);
      default:
        return Ferry.sftpWrite(props.hostId, file, content, mtime, size, options);
    }
  };

  const deleteCall = (file: string) => {
    switch (props.backend) {
      case "local":
        return Ferry.localDelete(file);
      case "ftp":
        return Ferry.ftpDelete(props.hostId, file);
      default:
        return Ferry.sftpDelete(props.hostId, file);
    }
  };

  const chmodCall = (file: string, mode: number) => {
    switch (props.backend) {
      case "local":
        return Ferry.localChmod(file, mode);
      case "ftp":
        return Ferry.ftpChmod(props.hostId, file, mode);
      default:
        return Ferry.sftpChmod(props.hostId, file, mode);
    }
  };

  const renameCall = (from: string, to: string) => {
    switch (props.backend) {
      case "local":
        return Ferry.localRename(from, to);
      case "ftp":
        return Ferry.ftpRename(props.hostId, from, to);
      default:
        return Ferry.sftpRename(props.hostId, from, to);
    }
  };

  const createDir = async () => {
    const name = newDirName().trim();
    if (!name || busy()) return;
    const invalid = invalidEntryName(name);
    if (invalid) {
      error.set(invalid);
      return;
    }
    busy.set(true);
    error.set("");
    try {
      await mkdirCall(joinRemote(path(), name));
      newDirName.set("");
      newDirOpen.set(false);
      refresh();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const createFile = async () => {
    const name = newFileName().trim();
    if (!name || busy()) return;
    const invalid = invalidEntryName(name);
    if (invalid) {
      error.set(invalid);
      return;
    }
    busy.set(true);
    error.set("");
    try {
      const full = joinRemote(path(), name);
      await writeCall(full, "", null, null);
      newFileName.set("");
      newFileOpen.set(false);
      refresh();
      props.onOpenFile(full);
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const doRename = async () => {
    const entry = renameEntry();
    const name = renameName().trim();
    if (!entry || !name || busy()) return;
    if (name === entry.name) {
      renameEntry.set(null);
      return;
    }
    const invalid = invalidEntryName(name);
    if (invalid) {
      error.set(invalid);
      return;
    }
    busy.set(true);
    error.set("");
    try {
      const from = joinRemote(path(), entry.name);
      const to = joinRemote(parentRemote(from), name);
      await renameCall(from, to);
      props.onRenamed?.(from, to);
      renameEntry.set(null);
      refresh();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const doChmod = async () => {
    const entry = permEntry();
    if (!entry || busy()) return;
    const text = permMode().trim().replace(/^0o/i, "");
    if (!/^[0-7]{1,4}$/.test(text)) {
      error.set("权限必须是 1–4 位八进制数字，例如 644");
      return;
    }
    const mode = Number.parseInt(text, 8);
    if (!Number.isFinite(mode) || mode < 0 || mode > 0o7777) {
      error.set("权限必须在 0000–7777 之间");
      return;
    }
    busy.set(true);
    error.set("");
    try {
      await chmodCall(joinRemote(path(), entry.name), mode);
      permEntry.set(null);
      refresh();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const doDelete = async () => {
    const entry = deleteEntry();
    if (!entry || busy()) return;
    busy.set(true);
    error.set("");
    try {
      const full = joinRemote(path(), entry.name);
      await deleteCall(full);
      props.onDeleted?.(full);
      deleteEntry.set(null);
      refresh();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const enqueueDownload = async (entry: FileEntry) => {
    actionEntry.set(null);
    error.set("");
    notice.set("");
    const full = joinRemote(path(), entry.name);
    try {
      let localPath = "";
      try {
        const chosen = await pickSavePath({
          fileName: entry.name,
          title: entry.isDir ? "选择目录下载位置" : "保存文件",
        });
        if (!chosen) return;
        localPath = chosen;
      } catch {
        // The save dialog is unavailable on mobile; use Downloads/Ferry.
        localPath = await Ferry.defaultDownloadPath(entry.name);
      }
      await Ferry.transferEnqueueDownload(
        JSON.stringify({
          backend: props.backend,
          hostId: props.hostId,
          remotePath: full,
          localPath,
          conflict: "overwrite",
        }),
      );
      notice.set(`已加入下载队列：${entry.name}`);
    } catch (e) {
      error.set(errorText(e));
    }
  };

  const enqueueUris = async (uris: string[]) => {
    error.set("");
    notice.set("");
    try {
      const raw = await Ferry.transferEnqueueUris(
        JSON.stringify({
          backend: props.backend,
          hostId: props.hostId,
          uris,
          remoteDir: path(),
          conflict: "rename",
        }),
      );
      const result = JSON.parse(raw) as { count?: number };
      notice.set(`已加入上传队列：${result.count ?? uris.length} 个文件`);
    } catch (e) {
      error.set(errorText(e));
    }
  };

  const enqueuePicked = async (files: (PickedFile | { file: File | null; name: string; status: "read" | "tooLarge" })[]) => {
    const skipped: string[] = [];
    let added = 0;
    error.set("");
    notice.set("");
    for (const picked of files) {
      if (picked.status === "tooLarge" || !picked.file) {
        skipped.push(picked.name);
        continue;
      }
      try {
        const bytes = await picked.file.bytes();
        const dataBase64 = bytesToBase64(bytes);
        await Ferry.transferEnqueueBytes(
          JSON.stringify({
            backend: props.backend,
            hostId: props.hostId,
            remotePath: joinRemote(path(), picked.name),
            name: picked.name,
            dataBase64,
            conflict: "rename",
          }),
        );
        added += 1;
      } catch (e) {
        error.set(errorText(e));
        return;
      }
    }
    if (added > 0) notice.set(`已加入上传队列：${added} 个文件`);
    if (skipped.length > 0) {
      error.set(`以下文件超过 64 MB，请直接拖入窗口上传：${skipped.slice(0, 3).join("、")}${skipped.length > 3 ? "…" : ""}`);
    }
  };

  const pickUpload = async () => {
    if (busy()) return;
    busy.set(true);
    notice.set("");
    error.set("");
    try {
      // Native dialog: returns paths, so files of any size upload without
      // crossing the JS bridge.
      try {
        const raw = await Ferry.pickUploadPaths();
        const paths = JSON.parse(raw) as string[];
        if (paths.length > 0) {
          await enqueueUris(paths);
        }
      } catch {
        // Web has no native open dialog; fall back to the picker's bytes.
        const picked = await Picker.pickFiles({ multiple: true, maxSize: PICK_MAX_BYTES });
        if (picked.length > 0) {
          await enqueuePicked(picked);
        }
      }
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const onDrop = (event: {
    uris: string[];
    files: { file: File | null; name: string; status: "read" | "tooLarge" }[];
  }) => {
    dragOver.set(false);
    if (event.uris.length > 0) {
      void enqueueUris(event.uris);
    } else if (event.files.length > 0) {
      void enqueuePicked(event.files);
    }
  };

  const width = props.width ?? 330;

  return (
    <View
      testID={tid("panel")}
      style={{
        width,
        backgroundColor: colors.panel,
        borderLeftWidth: 1,
        borderLeftColor: colors.border,
        flexDirection: "column",
        position: "relative",
        flex: 1,
      }}
      onFileDragEnter={() => dragOver.set(true)}
      onFileDragLeave={() => dragOver.set(false)}
      onFileDrop={onDrop}
    >
      <View style={{ padding: 10, borderBottomWidth: 1, borderBottomColor: colors.borderSoft, flexDirection: "column" }}>
        <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 8 }}>
          <Text style={{ color: colors.text, fontSize: 13, fontWeight: "bold", flex: 1 }}>文件</Text>
          <View style={{ flexDirection: "row", gap: 5 }}>
            <Button testID={tid("up")} onPress={goUp} style={{ ...secondaryButtonStyle, height: 26, paddingLeft: 7, paddingRight: 7 }}>
              <Text style={{ color: colors.text, fontSize: 11 }}>上级</Text>
            </Button>
            <Button testID={tid("refresh")} onPress={refresh} style={{ ...secondaryButtonStyle, height: 26, paddingLeft: 7, paddingRight: 7 }}>
              <Text style={{ color: colors.text, fontSize: 11 }}>刷新</Text>
            </Button>
            <Button
              testID={tid("upload")}
              onPress={() => void pickUpload()}
              style={{ ...secondaryButtonStyle, height: 26, paddingLeft: 7, paddingRight: 7 }}
            >
              <Text style={{ color: colors.accent, fontSize: 11 }}>{busy() ? "…" : "上传"}</Text>
            </Button>
          </View>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 4 }}>
          <Text style={{ color: colors.muted, fontSize: 11, fontFamily: monoFont, numberOfLines: 1, flex: 1 }}>
            {path() || "~"}
          </Text>
          <View style={{ flexDirection: "row", gap: 5 }}>
            <Button
              testID={tid("newdir")}
              onPress={() => {
                newFileOpen.set(false);
                newDirOpen.set(!newDirOpen());
              }}
              style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 6, paddingRight: 6 }}
            >
              <Text style={{ color: colors.text, fontSize: 10 }}>+ 目录</Text>
            </Button>
            <Button
              testID={tid("newfile")}
              onPress={() => {
                newDirOpen.set(false);
                newFileOpen.set(!newFileOpen());
              }}
              style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 6, paddingRight: 6 }}
            >
              <Text style={{ color: colors.text, fontSize: 10 }}>+ 文件</Text>
            </Button>
          </View>
        </View>
        <View style={{ marginTop: 6 }}>
          <Input
            testID={tid("search")}
            value={query()}
            onChange={(e) => query.set(e.value)}
            placeholder="筛选当前目录…"
            autoCapitalize="none"
            autoCorrect={false}
            style={{ ...inputStyle, height: 28, fontSize: 11 }}
          />
        </View>
        <If when={newDirOpen()}>
          <View style={{ flexDirection: "row", gap: 6, marginTop: 6 }}>
            <View style={{ flex: 1 }}>
              <Input
                testID={tid("newdir-name")}
                value={newDirName()}
                onChange={(e) => newDirName.set(e.value)}
                placeholder="新目录名称"
                style={{ ...inputStyle, height: 30, fontSize: 12 }}
                onSubmit={createDir}
              />
            </View>
            <Button testID={tid("newdir-create")} onPress={createDir} style={{ ...secondaryButtonStyle, height: 30 }}>
              <Text style={{ color: colors.text, fontSize: 11 }}>创建</Text>
            </Button>
          </View>
        </If>
        <If when={newFileOpen()}>
          <View style={{ flexDirection: "row", gap: 6, marginTop: 6 }}>
            <View style={{ flex: 1 }}>
              <Input
                testID={tid("newfile-name")}
                value={newFileName()}
                onChange={(e) => newFileName.set(e.value)}
                placeholder="新文件名称，如 README.md"
                style={{ ...inputStyle, height: 30, fontSize: 12 }}
                onSubmit={createFile}
              />
            </View>
            <Button testID={tid("newfile-create")} onPress={createFile} style={{ ...secondaryButtonStyle, height: 30 }}>
              <Text style={{ color: colors.text, fontSize: 11 }}>创建</Text>
            </Button>
          </View>
        </If>
      </View>

      <If when={error()}>
        <Text
          testID={tid("error")}
          style={{
            color: colors.danger,
            fontSize: 11,
            padding: 8,
            backgroundColor: "#2a1519",
            borderBottomWidth: 1,
            borderBottomColor: "#54313a",
          }}
        >
          {error()}
        </Text>
      </If>
      <If when={notice()}>
        <Text
          testID={tid("notice")}
          style={{
            color: colors.green,
            fontSize: 11,
            padding: 8,
            backgroundColor: "#14251b",
            borderBottomWidth: 1,
            borderBottomColor: "#24402e",
          }}
        >
          {notice()}
        </Text>
      </If>

      <If when={loading()}>
        <Text style={{ color: colors.muted, fontSize: 12, padding: 12 }}>正在读取目录…</Text>
      </If>

      <Scroll style={{ flex: 1 }}>
        <View style={{ flexDirection: "column", paddingTop: 4, paddingBottom: 8 }}>
          <Each of={filtered()} key={(e) => `${e.name}:${e.size}:${e.mtime ?? 0}:${e.permissions ?? 0}`}>
            {(item) => {
              const e = item();
              return (
                <View style={{ flexDirection: "row", alignItems: "center" }}>
                  <Button
                    testID={tid(`entry-${e.name}`)}
                    onPress={() => openEntry(e)}
                    style={{
                      flex: 1,
                      height: 30,
                      flexDirection: "row",
                      alignItems: "center",
                      paddingLeft: 10,
                      paddingRight: 4,
                      backgroundColor: "transparent",
                    }}
                    hoverStyle={{ backgroundColor: colors.panelAlt }}
                  >
                    <Text style={{ width: 18, color: e.isDir ? colors.accent : colors.faint, fontSize: 11 }}>
                      {e.isDir ? "▸" : "·"}
                    </Text>
                    <Text style={{ flex: 1, color: colors.text, fontSize: 12, numberOfLines: 1 }}>
                      {e.name}
                      {e.isSymlink ? " ↗" : ""}
                    </Text>
                    <If when={!e.isDir}>
                      <Text style={{ color: colors.faint, fontSize: 10 }}>{formatSize(e.size)}</Text>
                    </If>
                  </Button>
                  <Button
                    testID={tid(`actions-${e.name}`)}
                    onPress={() => {
                      notice.set("");
                      actionEntry.set(e);
                    }}
                    style={{
                      width: 26,
                      height: 30,
                      alignItems: "center",
                      justifyContent: "center",
                      backgroundColor: "transparent",
                    }}
                    hoverStyle={{ backgroundColor: colors.panelAlt }}
                  >
                    <Text style={{ color: colors.faint, fontSize: 14 }}>⋯</Text>
                  </Button>
                </View>
              );
            }}
          </Each>
          <If when={!loading() && entries().length === 0 && !error()}>
            <Text style={{ color: colors.faint, fontSize: 12, padding: 12 }}>空目录</Text>
          </If>
          <If when={!loading() && entries().length > 0 && filtered().length === 0}>
            <Text style={{ color: colors.faint, fontSize: 12, padding: 12 }}>没有匹配的文件</Text>
          </If>
        </View>
      </Scroll>

      <View style={{ padding: 10, borderTopWidth: 1, borderTopColor: colors.borderSoft }}>
        <Text style={{ color: colors.faint, fontSize: 10, numberOfLines: 2 }}>
          拖入文件或目录即可上传；单击文本/代码文件在编辑器中打开；⋯ 可下载、重命名或删除。
        </Text>
      </View>

      <If when={dragOver()}>
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
            backgroundColor: "rgba(110, 168, 254, 0.14)",
            borderWidth: 2,
            borderColor: colors.accent,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Text style={{ color: colors.accent, fontSize: 13, fontWeight: "bold" }}>松开以上传到当前目录</Text>
        </View>
      </If>

      {/* Entry actions */}
      <If when={actionEntry()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) actionEntry.set(null);
          }}
          style={{ width: 360, margin: "auto", backgroundColor: colors.panel, borderWidth: 1, borderColor: colors.border, borderRadius: 12, padding: 18 }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.text, fontSize: 15, fontWeight: "bold", marginBottom: 4, numberOfLines: 1 }}>
              {actionEntry()?.name}
            </Text>
            <Text style={{ color: colors.muted, fontSize: 11, fontFamily: monoFont, marginBottom: 14, numberOfLines: 2 }}>
              {joinRemote(path(), actionEntry()?.name ?? "")}
            </Text>
            <View style={{ flexDirection: "column", gap: 6 }}>
              <Button
                testID={tid("action-open")}
                onPress={() => {
                  const entry = actionEntry();
                  actionEntry.set(null);
                  if (entry) openEntry(entry);
                }}
                style={{ ...secondaryButtonStyle, height: 34 }}
              >
                <Text style={{ color: colors.text, fontSize: 12 }}>{actionEntry()?.isDir ? "打开目录" : "打开"}</Text>
              </Button>
              <Button
                testID={tid("action-download")}
                onPress={() => {
                  const entry = actionEntry();
                  if (entry) void enqueueDownload(entry);
                }}
                style={{ ...secondaryButtonStyle, height: 34 }}
              >
                <Text style={{ color: colors.accent, fontSize: 12 }}>{actionEntry()?.isDir ? "下载目录" : "下载到本机…"}</Text>
              </Button>
              <Button
                testID={tid("action-chmod")}
                onPress={() => {
                  const entry = actionEntry();
                  actionEntry.set(null);
                  if (entry) {
                    permEntry.set(entry);
                    permMode.set(((entry.permissions ?? 0o644) & 0o7777).toString(8).padStart(3, "0"));
                  }
                }}
                style={{ ...secondaryButtonStyle, height: 34 }}
              >
                <Text style={{ color: colors.text, fontSize: 12 }}>
                  权限…{actionEntry()?.permissions != null ? `（当前 ${((actionEntry()?.permissions ?? 0) & 0o7777).toString(8).padStart(3, "0")}）` : ""}
                </Text>
              </Button>
              <Button
                testID={tid("action-rename")}
                onPress={() => {
                  const entry = actionEntry();
                  actionEntry.set(null);
                  if (entry) {
                    renameEntry.set(entry);
                    renameName.set(entry.name);
                  }
                }}
                style={{ ...secondaryButtonStyle, height: 34 }}
              >
                <Text style={{ color: colors.text, fontSize: 12 }}>重命名…</Text>
              </Button>
              <Button
                testID={tid("action-delete")}
                onPress={() => {
                  const entry = actionEntry();
                  actionEntry.set(null);
                  if (entry) deleteEntry.set(entry);
                }}
                style={{ ...dangerButtonStyle, height: 34 }}
              >
                <Text style={{ color: colors.danger, fontSize: 12 }}>删除</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>

      {/* Permissions */}
      <If when={permEntry()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) permEntry.set(null);
          }}
          style={{ width: 380, margin: "auto", backgroundColor: colors.panel, borderWidth: 1, borderColor: colors.border, borderRadius: 12, padding: 20 }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.text, fontSize: 15, fontWeight: "bold", marginBottom: 6 }}>修改权限</Text>
            <Text style={{ color: colors.muted, fontSize: 11, fontFamily: monoFont, marginBottom: 12, numberOfLines: 1 }}>
              {joinRemote(path(), permEntry()?.name ?? "")}
            </Text>
            <Input
              testID={tid("chmod-input")}
              value={permMode()}
              onChange={(e) => permMode.set(e.value)}
              placeholder="644"
              onSubmit={doChmod}
              style={{ ...inputStyle, marginBottom: 8 }}
            />
            <Text style={{ color: colors.faint, fontSize: 10, marginBottom: 12 }}>八进制权限，例如 644、755、600</Text>
            <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
              <Button onPress={() => permEntry.set(null)} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
              </Button>
              <Button testID={tid("chmod-confirm")} onPress={doChmod} style={{ ...secondaryButtonStyle, borderColor: colors.accent }}>
                <Text style={{ color: colors.accent, fontSize: 12 }}>应用</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>

      {/* Rename */}
      <If when={renameEntry()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) renameEntry.set(null);
          }}
          style={{ width: 400, margin: "auto", backgroundColor: colors.panel, borderWidth: 1, borderColor: colors.border, borderRadius: 12, padding: 20 }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.text, fontSize: 15, fontWeight: "bold", marginBottom: 10 }}>重命名</Text>
            <Input
              testID={tid("rename-input")}
              value={renameName()}
              onChange={(e) => renameName.set(e.value)}
              placeholder="新名称"
              onSubmit={doRename}
              style={{ ...inputStyle, marginBottom: 14 }}
            />
            <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
              <Button onPress={() => renameEntry.set(null)} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
              </Button>
              <Button testID={tid("rename-confirm")} onPress={doRename} style={{ ...secondaryButtonStyle, borderColor: colors.accent }}>
                <Text style={{ color: colors.accent, fontSize: 12 }}>重命名</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>

      {/* Delete confirm */}
      <If when={deleteEntry()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) deleteEntry.set(null);
          }}
          style={{ width: 400, margin: "auto", backgroundColor: colors.panel, borderWidth: 1, borderColor: colors.border, borderRadius: 12, padding: 20 }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.danger, fontSize: 15, fontWeight: "bold", marginBottom: 8 }}>删除确认</Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
              确定删除 {deleteEntry()?.isDir ? "目录" : "文件"} “{deleteEntry()?.name}” 吗？非空目录需要先清空。
            </Text>
            <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
              <Button onPress={() => deleteEntry.set(null)} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
              </Button>
              <Button
                testID={tid("delete-confirm")}
                onPress={doDelete}
                style={{ ...dangerButtonStyle, backgroundColor: "#4a2027" }}
              >
                <Text style={{ color: "#fff", fontSize: 12 }}>删除</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>
    </View>
  );
}
