import { computed, effect, PanResponder, safeArea, signal, Storage, Text, View, windowSize } from "nsh";
import { Button, Dialog, Editor } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { Ferry } from "ferry-native";
import type { FileText, FileStat, Host } from "./model";
import {
  LOCAL_HOST_ID,
  encodingLabel,
  errorText,
  formatSize,
  joinRemote,
  languageFor,
  lineEndingLabel,
  parentRemote,
} from "./model";
import { colors, dangerButtonStyle, monoFont, primaryButtonStyle, secondaryButtonStyle } from "./theme";
import { bytesToBase64, FilePanel } from "./FilePanel";
import { EditorEncodingDialog } from "./EditorEncodingDialog";
import { TerminalSessionView } from "./TerminalSession";
import { PortForwardDialog } from "./PortForwardDialog";
import type { ConnState, SessionEntry, SessionInfo } from "./TerminalSession";

function StatusDot(props: { state: ConnState }) {
  const color = () => {
    switch (props.state) {
      case "connected":
        return colors.green;
      case "connecting":
        return colors.amber;
      case "error":
        return colors.danger;
      default:
        return colors.faint;
    }
  };
  return (
    <View
      style={{
        width: 8,
        height: 8,
        borderRadius: 4,
        backgroundColor: color(),
        marginRight: 6,
      }}
    />
  );
}

function stateLabel(state: ConnState): string {
  switch (state) {
    case "connected":
      return "已连接";
    case "connecting":
      return "连接中…";
    case "error":
      return "连接失败";
    default:
      return "已断开";
  }
}

interface StoredWorkspace {
  tabs?: number;
  titles?: Record<string, string>;
  activeTab?: string;
  splitWith?: string | null;
  splitRatio?: number;
  panes?: string[];
  paneRatios?: number[];
  sidebarOpen?: boolean;
  editorPath?: string | null;
}

function PaneDivider(props: {
  index: number;
  ratios: () => number[];
  width: () => number;
  testID: string;
  onRatios: (next: number[]) => void;
}) {
  const start = signal<number[]>([]);
  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onMoveShouldSetPanResponder: () => true,
    onPanResponderGrant: () => start.set([...props.ratios()]),
    onPanResponderMove: (_event, gesture) => {
      const width = props.width();
      const ratios = start();
      if (width <= 0 || ratios.length <= props.index + 1) return;
      const total = ratios[props.index] + ratios[props.index + 1];
      const nextLeft = Math.min(
        total - 0.15,
        Math.max(0.15, ratios[props.index] + gesture.dx / width),
      );
      const next = [...ratios];
      next[props.index] = nextLeft;
      next[props.index + 1] = total - nextLeft;
      props.onRatios(next);
    },
    onPanResponderTerminationRequest: () => false,
  });
  const left = () => {
    const ratios = props.ratios();
    return ratios.slice(0, props.index + 1).reduce((a, b) => a + b, 0) * 100;
  };
  return (
    <View
      testID={props.testID}
      {...pan.panHandlers}
      style={{
        position: "absolute",
        top: 0,
        bottom: 0,
        left: `${left()}%`,
        width: 8,
        marginLeft: -4,
        zIndex: 10,
        cursor: "col-resize",
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <View style={{ width: 1, height: "100%", backgroundColor: colors.border }} />
    </View>
  );
}

export function Workspace(props: { host: Host; onBack: () => void }) {
  const host = props.host;
  const isLocal = host.id === LOCAL_HOST_ID;
  const compact = computed(() => windowSize().width < 700);
  const stateKey = `ferry.workspace.${host.id}`;
  const restored = signal(false);

  // Sessions: one host, many terminal sessions.
  const firstEntry: SessionEntry = { id: "term-1", control: {} };
  let nextSessionId = 2;
  const sessions = signal<SessionEntry[]>([firstEntry]);
  const activeTab = signal<string>(firstEntry.id);
  const infos = signal<Record<string, SessionInfo>>({
    [firstEntry.id]: { state: "connecting", error: "", title: "", cwd: null },
  });
  const sidebarOpen = signal(windowSize().width >= 700);
  const findOpen = signal(false);
  const MAX_PANES = 4;
  const panes = signal<string[]>([firstEntry.id]);
  const paneRatios = signal<number[]>([1]);
  const splitWidth = signal(0);
  const forwardsOpen = signal(false);
  const dropHover = signal(false);
  const dropNotice = signal("");

  const fallbackTab = () => sessions()[0]?.id ?? "editor";

  const normalizeRatios = (ratios: number[]) => {
    const clean = ratios.map((r) => (Number.isFinite(r) && r > 0 ? r : 1));
    const sum = clean.reduce((a, b) => a + b, 0) || clean.length || 1;
    return clean.map((r) => r / sum);
  };

  const createSession = (asPane: boolean) => {
    const id = `term-${nextSessionId++}`;
    const entry: SessionEntry = { id, control: {} };
    sessions.update((list) => [...list, entry]);
    infos.update((prev) => ({ ...prev, [id]: { state: "connecting", error: "", title: "", cwd: null } }));
    if (asPane && !compact() && panes().length < MAX_PANES) {
      const next = [...panes(), id];
      panes.set(next);
      paneRatios.set(next.map(() => 1 / next.length));
    } else {
      panes.set([id]);
      paneRatios.set([1]);
    }
    activeTab.set(id);
    findOpen.set(false);
    return id;
  };

  const addSession = () => createSession(false);

  const addPane = () => {
    if (compact() || panes().length >= MAX_PANES) return;
    if (activeTab() === "editor") {
      const base = fallbackTab();
      activeTab.set(base);
      if (!panes().includes(base)) {
        panes.set([base]);
        paneRatios.set([1]);
      }
    }
    createSession(true);
  };

  const collapsePanes = () => {
    const id = activeTab() === "editor" ? fallbackTab() : activeTab();
    panes.set([id]);
    paneRatios.set([1]);
  };

  const selectSession = (id: string) => {
    if (panes().includes(id)) {
      activeTab.set(id);
      return;
    }
    panes.set([id]);
    paneRatios.set([1]);
    activeTab.set(id);
  };

  const closeSession = (id: string) => {
    const list = sessions();
    if (list.length <= 1) return;
    const index = list.findIndex((entry) => entry.id === id);
    if (index < 0) return;
    const rest = list.filter((entry) => entry.id !== id);
    sessions.set(rest);
    infos.update((prev) => {
      const next = { ...prev };
      delete next[id];
      return next;
    });
    const paneIndex = panes().indexOf(id);
    if (paneIndex >= 0) {
      const nextPanes = panes().filter((pane) => pane !== id);
      const nextRatios = paneRatios().filter((_, i) => i !== paneIndex);
      panes.set(nextPanes);
      paneRatios.set(normalizeRatios(nextRatios));
    }
    if (activeTab() === id) {
      const neighbor = rest[Math.min(index, rest.length - 1)];
      const nextActive = panes()[0] ?? neighbor?.id ?? "editor";
      activeTab.set(nextActive);
      if (nextActive !== "editor" && panes().length === 0) {
        panes.set([nextActive]);
        paneRatios.set([1]);
      }
    }
  };

  const updateInfo = (id: string, patch: Partial<SessionInfo>) => {
    infos.update((prev) => {
      const base = prev[id] ?? { state: "connecting" as ConnState, error: "", title: "", cwd: null };
      return { ...prev, [id]: { ...base, ...patch } };
    });
  };

  const activeEntry = computed(() => sessions().find((entry) => entry.id === activeTab()) ?? null);
  const activeInfo = computed<SessionInfo>(() => {
    return infos()[activeTab()] ?? { state: "closed", error: "", title: "", cwd: null };
  });
  const activeState = computed(() => activeInfo().state);
  const activeError = computed(() => activeInfo().error);
  const activeTitle = computed(() => activeInfo().title);
  const activeCwd = computed(() => (activeEntry() ? activeInfo().cwd : null));

  const reconnectActive = () => {
    activeEntry()?.control.reconnect?.();
  };

  // File + editor
  const fileError = signal("");
  const editorPath = signal<string | null>(null);
  const editorContent = signal("");
  const editorOrig = signal("");
  const editorSize = signal<number | null>(null);
  const editorMtime = signal<number | null>(null);
  const editorDirty = signal(false);
  const editorSaving = signal(false);
  const editorLoading = signal(false);
  const editorMessage = signal("");
  const editorEncoding = signal("utf-8");
  const editorBom = signal(false);
  const editorLineEnding = signal("lf");
  const encodingOpen = signal(false);
  const conflict = signal<{ size: number | null; mtime: number | null } | null>(null);
  const discard = signal<
    null | { kind: "close" } | { kind: "back" } | { kind: "open"; path: string }
  >(null);
  let openSeq = 0;

  const doOpen = async (path: string) => {
    const seq = ++openSeq;
    editorLoading.set(true);
    fileError.set("");
    editorMessage.set("");
    try {
      const raw = isLocal
        ? await Ferry.localRead(path)
        : await Ferry.sftpRead(host.id, path);
      if (seq !== openSeq) return;
      const file = JSON.parse(raw) as FileText;
      editorPath.set(file.path);
      editorContent.set(file.content);
      editorOrig.set(file.content);
      editorSize.set(file.size);
      editorMtime.set(file.mtime);
      editorEncoding.set(file.encoding ?? "utf-8");
      editorBom.set(file.bom ?? false);
      editorLineEnding.set(file.lineEnding ?? "lf");
      editorDirty.set(false);
      activeTab.set("editor");
    } catch (e) {
      if (seq === openSeq) fileError.set(errorText(e));
    } finally {
      if (seq === openSeq) editorLoading.set(false);
    }
  };

  const openFile = (path: string) => {
    // Clicking the file that is already open just brings the editor forward;
    // reloading it would silently discard unsaved edits.
    if (editorPath() === path) {
      activeTab.set("editor");
      return;
    }
    if (editorDirty()) {
      discard.set({ kind: "open", path });
      return;
    }
    void doOpen(path);
  };

  const save = async (force: boolean) => {
    const path = editorPath();
    if (!path || editorSaving()) return;
    editorSaving.set(true);
    editorMessage.set("");
    try {
      const options = JSON.stringify({
        encoding: editorEncoding(),
        bom: editorBom(),
        lineEnding: editorLineEnding(),
      });
      const raw = isLocal
        ? await Ferry.localWrite(
            path,
            editorContent(),
            force ? null : editorMtime(),
            force ? null : editorSize(),
            options,
          )
        : await Ferry.sftpWrite(
            host.id,
            path,
            editorContent(),
            force ? null : editorMtime(),
            force ? null : editorSize(),
            options,
          );
      const st = JSON.parse(raw) as FileStat;
      editorMtime.set(st.mtime);
      editorSize.set(st.size);
      editorOrig.set(editorContent());
      editorDirty.set(false);
      editorMessage.set("已保存");
      conflict.set(null);
    } catch (e) {
      const msg = errorText(e);
      if (msg.startsWith("CONFLICT:")) {
        try {
          const info = JSON.parse(msg.slice("CONFLICT:".length)) as { size?: number; mtime?: number };
          conflict.set({ size: info.size ?? null, mtime: info.mtime ?? null });
        } catch {
          conflict.set({ size: null, mtime: null });
        }
      } else {
        editorMessage.set(msg);
      }
    } finally {
      editorSaving.set(false);
    }
  };

  const reloadEditor = () => {
    const path = editorPath();
    conflict.set(null);
    if (path) void doOpen(path);
  };

  const discardAndDo = () => {
    const pending = discard();
    discard.set(null);
    if (!pending) return;
    if (pending.kind === "open") {
      void doOpen(pending.path);
    } else if (pending.kind === "back") {
      props.onBack();
    } else {
      editorPath.set(null);
      editorDirty.set(false);
      editorContent.set("");
      editorOrig.set("");
      activeTab.set(fallbackTab());
    }
  };

  const closeEditor = () => {
    if (editorDirty()) {
      discard.set({ kind: "close" });
    } else {
      editorPath.set(null);
      activeTab.set(fallbackTab());
    }
  };

  const back = () => {
    if (editorDirty()) {
      discard.set({ kind: "back" });
    } else {
      props.onBack();
    }
  };

  const handleRenamed = (from: string, to: string) => {
    const current = editorPath();
    if (!current) return;
    if (current === from) {
      editorPath.set(to);
    } else if (current.startsWith(from + "/")) {
      editorPath.set(to + current.slice(from.length));
    }
  };

  const showDropNotice = (text: string) => {
    dropNotice.set(text);
    setTimeout(() => dropNotice.set(""), 4000);
  };

  const dropTargetDir = () => {
    const cwd = activeCwd();
    if (cwd) return cwd;
    const open = editorPath();
    return open ? parentRemote(open) : "";
  };

  const enqueueWorkspaceDrop = async (event: {
    uris: string[];
    files: { file: File | null; name: string; status: "read" | "tooLarge" }[];
  }) => {
    dropHover.set(false);
    const dir = dropTargetDir();
    const backend = isLocal ? "local" : "sftp";
    try {
      if (event.uris.length > 0) {
        const raw = await Ferry.transferEnqueueUris(
          JSON.stringify({
            backend,
            hostId: host.id,
            uris: event.uris,
            remoteDir: dir,
            conflict: "rename",
          }),
        );
        const result = JSON.parse(raw) as { count?: number };
        showDropNotice(`已加入上传队列：${result.count ?? event.uris.length} 个文件 → ${dir || "~"}`);
        return;
      }
      let added = 0;
      const skipped: string[] = [];
      for (const picked of event.files) {
        if (picked.status === "tooLarge" || !picked.file) {
          skipped.push(picked.name);
          continue;
        }
        const bytes = await picked.file.bytes();
        await Ferry.transferEnqueueBytes(
          JSON.stringify({
            backend,
            hostId: host.id,
            remotePath: joinRemote(dir, picked.name),
            name: picked.name,
            dataBase64: bytesToBase64(bytes),
            conflict: "rename",
          }),
        );
        added += 1;
      }
      if (added > 0) showDropNotice(`已加入上传队列：${added} 个文件 → ${dir || "~"}`);
      if (skipped.length > 0) showDropNotice(`文件超过 64 MB，请从桌面拖入：${skipped.slice(0, 2).join("、")}`);
    } catch (e) {
      showDropNotice(errorText(e));
    }
  };

  const handleDeleted = (path: string) => {
    const current = editorPath();
    if (!current) return;
    if (current === path || current.startsWith(path + "/")) {
      editorPath.set(null);
      editorDirty.set(false);
      editorContent.set("");
      editorOrig.set("");
      activeTab.set(fallbackTab());
    }
  };

  const restoreWorkspace = async () => {
    try {
      const raw = await Storage.getItem(stateKey);
      if (raw) {
        const state = JSON.parse(raw) as StoredWorkspace;
        const legacyPanes =
          state.splitWith && state.activeTab && state.splitWith !== state.activeTab
            ? [state.activeTab, state.splitWith]
            : [];
        const requestedPanes = (state.panes && state.panes.length > 0 ? state.panes : legacyPanes)
          .filter((id) => id && id !== "editor")
          .slice(0, 4);
        const count = Math.min(8, Math.max(1, state.tabs ?? 1, requestedPanes.length));
        const existing = sessions();
        if (count > existing.length) {
          const added: SessionEntry[] = [];
          const addedInfos: Record<string, SessionInfo> = {};
          for (let i = existing.length + 1; i <= count; i += 1) {
            const id = `term-${i}`;
            added.push({ id, control: {} });
            addedInfos[id] = {
              state: "connecting",
              error: "",
              title: state.titles?.[id] ?? "",
              cwd: null,
            };
          }
          sessions.update((list) => [...list, ...added]);
          infos.update((prev) => ({ ...prev, ...addedInfos }));
          nextSessionId = Math.max(nextSessionId, count + 1);
        }
        if (state.titles) {
          infos.update((prev) => {
            const next = { ...prev };
            for (const [id, title] of Object.entries(state.titles ?? {})) {
              if (next[id] && !next[id].title && title) {
                next[id] = { ...next[id], title };
              }
            }
            return next;
          });
        }
        sidebarOpen.set(compact() ? false : (state.sidebarOpen ?? true));
        let editorOpened = false;
        if (state.editorPath) {
          await doOpen(state.editorPath);
          editorOpened = editorPath() !== null;
        }
        const ids = new Set(sessions().map((entry) => entry.id));
        const wanted = state.activeTab;
        if (wanted === "editor" && editorOpened) {
          activeTab.set("editor");
        } else if (wanted && ids.has(wanted)) {
          activeTab.set(wanted);
        } else if (wanted === "editor") {
          activeTab.set(fallbackTab());
        }
        const validPanes = requestedPanes.filter((id) => ids.has(id));
        if (!compact() && validPanes.length > 1) {
          let nextPanes = validPanes;
          if (!nextPanes.includes(activeTab()) && activeTab() !== "editor") {
            nextPanes = [activeTab(), ...nextPanes.filter((id) => id !== activeTab())];
          }
          panes.set(nextPanes);
          if (state.paneRatios && state.paneRatios.length === nextPanes.length) {
            paneRatios.set(normalizeRatios(state.paneRatios));
          } else if (legacyPanes.length === 2 && typeof state.splitRatio === "number") {
            const left = Math.min(0.8, Math.max(0.2, state.splitRatio));
            paneRatios.set([left, 1 - left]);
          } else {
            paneRatios.set(nextPanes.map(() => 1 / nextPanes.length));
          }
        } else {
          const only = activeTab() === "editor" ? fallbackTab() : activeTab();
          panes.set([only]);
          paneRatios.set([1]);
        }
      }
    } catch {
      // Corrupted state is ignored; the workspace opens fresh.
    } finally {
      restored.set(true);
    }
  };

  void restoreWorkspace();
  effect(() => {
    if (!restored()) return;
    const titles: Record<string, string> = {};
    for (const [id, info] of Object.entries(infos())) {
      titles[id] = info.title;
    }
    const state: StoredWorkspace = {
      tabs: sessions().length,
      titles,
      activeTab: activeTab(),
      panes: panes(),
      paneRatios: paneRatios(),
      sidebarOpen: sidebarOpen(),
      editorPath: editorPath(),
    };
    void Storage.setItem(stateKey, JSON.stringify(state));
  });

  return (
    <View style={{ flex: 1, flexDirection: "column", backgroundColor: colors.bg, paddingBottom: safeArea().bottom }}>
      {/* Header */}
      <View
        desktop={{ windowDrag: true }}
        style={{
          minHeight: 48,
          flexDirection: "row",
          flexWrap: "wrap",
          alignItems: "center",
          paddingLeft: Math.max(10, titleBar().left + 8),
          paddingRight: Math.max(12, titleBar().right + 8),
          paddingTop: safeArea().top + 6,
          paddingBottom: 6,
          gap: 6,
          backgroundColor: colors.panel,
          borderBottomWidth: 1,
          borderBottomColor: colors.border,
        }}
      >
        <Button testID="workspace-back" onPress={back} style={{ ...secondaryButtonStyle, height: 30, marginRight: 12 }}>
          <Text style={{ color: colors.text, fontSize: 12 }}>← 主机</Text>
        </Button>
        <View style={{ flexDirection: "column", flex: 1 }}>
          <View style={{ flexDirection: "row", alignItems: "center" }}>
            <StatusDot state={activeState()} />
            <Text style={{ color: colors.text, fontSize: 14, fontWeight: "bold" }}>{host.name}</Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginLeft: 8 }}>
              {isLocal ? "本机 shell · 桌面 PTY" : `${host.username}@${host.host}:${host.port}`}
            </Text>
          </View>
          <Text style={{ color: colors.muted, fontSize: 10, marginTop: 1, numberOfLines: 1 }}>
            {stateLabel(activeState())}
            {activeTitle() ? ` · ${activeTitle()}` : ""}
            {activeCwd() ? ` · ${activeCwd()}` : ""}
          </Text>
        </View>
        <Button
          testID="open-forwards"
          onPress={() => forwardsOpen.set(true)}
          style={{ ...secondaryButtonStyle, height: 30, marginRight: 8 }}
        >
          <Text style={{ color: colors.text, fontSize: 12 }}>转发</Text>
        </Button>
        <If when={!compact() && panes().length < MAX_PANES}>
          <Button
            testID="add-pane"
            onPress={addPane}
            style={{ ...secondaryButtonStyle, height: 30, marginRight: 8 }}
          >
            <Text style={{ color: colors.text, fontSize: 12 }}>+ 分屏</Text>
          </Button>
        </If>
        <If when={!compact() && panes().length > 1}>
          <Button
            testID="collapse-panes"
            onPress={collapsePanes}
            style={{ ...secondaryButtonStyle, height: 30, marginRight: 8 }}
          >
            <Text style={{ color: colors.text, fontSize: 12 }}>单栏</Text>
          </Button>
        </If>
        <Button
          testID="toggle-files"
          onPress={() => sidebarOpen.set(!sidebarOpen())}
          style={{ ...secondaryButtonStyle, height: 30, marginRight: 8 }}
        >
          <Text style={{ color: colors.text, fontSize: 12 }}>
            {compact() ? "文件" : sidebarOpen() ? "隐藏文件" : "显示文件"}
          </Text>
        </Button>
        <If when={activeState() !== "connecting" && activeState() !== "connected"}>
          <Button testID="workspace-reconnect" onPress={reconnectActive} style={{ ...secondaryButtonStyle, height: 30 }}>
            <Text style={{ color: colors.text, fontSize: 12 }}>重新连接</Text>
          </Button>
        </If>
      </View>

      {/* Connection banner */}
      <If when={activeError()}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            paddingLeft: 12,
            paddingRight: 12,
            paddingTop: 8,
            paddingBottom: 8,
            backgroundColor: activeState() === "error" ? "#2a1519" : "#1d2432",
            borderBottomWidth: 1,
            borderBottomColor: activeState() === "error" ? "#54313a" : colors.border,
          }}
        >
          <Text style={{ flex: 1, color: activeState() === "error" ? colors.danger : colors.muted, fontSize: 12 }}>
            {activeError()}
          </Text>
          <If when={activeState() !== "connecting"}>
            <Button onPress={reconnectActive} style={{ ...secondaryButtonStyle, height: 26 }}>
              <Text style={{ color: colors.text, fontSize: 11 }}>重试</Text>
            </Button>
          </If>
        </View>
      </If>

      {/* Editor open errors stay visible even when the file sidebar is closed. */}
      <If when={fileError()}>
        <View
          testID="editor-error"
          style={{
            flexDirection: "row",
            alignItems: "center",
            paddingLeft: 12,
            paddingRight: 12,
            paddingTop: 8,
            paddingBottom: 8,
            backgroundColor: "#2a1519",
            borderBottomWidth: 1,
            borderBottomColor: "#54313a",
          }}
        >
          <Text style={{ flex: 1, color: colors.danger, fontSize: 12 }}>{fileError()}</Text>
          <Button onPress={() => fileError.set("")} style={{ ...secondaryButtonStyle, height: 26 }}>
            <Text style={{ color: colors.text, fontSize: 11 }}>关闭提示</Text>
          </Button>
        </View>
      </If>

      {/* Tabs */}
      <View
        style={{
          minHeight: 34,
          flexDirection: "row",
          flexWrap: "wrap",
          alignItems: "stretch",
          backgroundColor: colors.bg,
          borderBottomWidth: 1,
          borderBottomColor: colors.borderSoft,
        }}
      >
        <Each of={sessions()} key={(entry) => entry.id}>
          {(item) => {
            const entry = item();
            const active = () => activeTab() === entry.id;
            const title = () => infos()[entry.id]?.title || "终端";
            return (
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "stretch",
                  borderBottomWidth: 2,
                  borderBottomColor: active() ? colors.accent : "transparent",
                }}
              >
                <Button
                  testID={`tab-${entry.id}`}
                  onPress={() => selectSession(entry.id)}
                  style={{
                    paddingLeft: 12,
                    paddingRight: 8,
                    alignItems: "center",
                    justifyContent: "center",
                    backgroundColor: "transparent",
                  }}
                >
                  <Text style={{ color: active() ? colors.text : colors.muted, fontSize: 12 }}>{title()}</Text>
                </Button>
                <If when={sessions().length > 1}>
                  <Button
                    testID={`close-${entry.id}`}
                    onPress={() => closeSession(entry.id)}
                    style={{
                      paddingLeft: 2,
                      paddingRight: 8,
                      alignItems: "center",
                      justifyContent: "center",
                      backgroundColor: "transparent",
                    }}
                  >
                    <Text style={{ color: colors.faint, fontSize: 12 }}>×</Text>
                  </Button>
                </If>
              </View>
            );
          }}
        </Each>
        <Button
          testID="new-session"
          onPress={addSession}
          style={{
            paddingLeft: 10,
            paddingRight: 10,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: "transparent",
          }}
        >
          <Text style={{ color: colors.muted, fontSize: 14 }}>+</Text>
        </Button>
        <If when={editorPath()}>
          <Button
            testID="tab-editor"
            onPress={() => activeTab.set("editor")}
            style={{
              paddingLeft: 14,
              paddingRight: 14,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "center",
              borderBottomWidth: 2,
              borderBottomColor: activeTab() === "editor" ? colors.accent : "transparent",
              backgroundColor: "transparent",
            }}
          >
            <Text style={{ color: activeTab() === "editor" ? colors.text : colors.muted, fontSize: 12 }}>
              {editorDirty() ? "● " : ""}
              {editorPath()?.split("/").pop()}
            </Text>
          </Button>
        </If>
        <View style={{ flex: 1 }} />
        <Button
          testID="open-find"
          onPress={() => findOpen.set(!findOpen())}
          style={{ ...secondaryButtonStyle, height: 26, marginRight: 8, alignSelf: "center" }}
        >
          <Text style={{ color: colors.text, fontSize: 11 }}>查找</Text>
        </Button>
        <If when={editorLoading()}>
          <Text style={{ color: colors.muted, fontSize: 11, paddingRight: 12, alignSelf: "center" }}>正在打开文件…</Text>
        </If>
      </View>

      {/* Workspace body */}
      <View style={{ flex: 1, flexDirection: "row", position: "relative" }}>
        <View
          testID="workspace-drop"
          style={{ flex: 1, flexDirection: "column", position: "relative" }}
          onFileDragEnter={() => dropHover.set(true)}
          onFileDragLeave={() => dropHover.set(false)}
          onFileDrop={(event) => void enqueueWorkspaceDrop(event)}
        >
          {/* Terminal sessions stay mounted while switching tabs. */}
          <View
            style={{
              flex: 1,
              flexDirection: panes().length > 1 && activeTab() !== "editor" ? "row" : "column",
              display: activeTab() === "editor" ? "none" : "flex",
              position: "relative",
            }}
            onLayout={(e) => splitWidth.set(e.bounds.size.width)}
          >
            <Each of={sessions()} key={(entry) => entry.id}>
              {(item) => {
                const entry = item();
                const isActive = () => activeTab() === entry.id;
                const paneIndex = () => panes().indexOf(entry.id);
                const isVisible = () => activeTab() !== "editor" && paneIndex() >= 0;
                return (
                  <TerminalSessionView
                    host={host}
                    isLocal={isLocal}
                    entry={entry}
                    visible={isVisible()}
                    active={isActive()}
                    findVisible={findOpen() && isActive()}
                    paneFlex={paneIndex() >= 0 ? (paneRatios()[paneIndex()] ?? 1) : 1}
                    onCloseFind={() => findOpen.set(false)}
                    onFocusPane={() => activeTab.set(entry.id)}
                    onInfo={(patch) => updateInfo(entry.id, patch)}
                  />
                );
              }}
            </Each>
            <If when={activeTab() !== "editor" && !compact() && panes().length > 1}>
              <Each
                of={Array.from({ length: panes().length - 1 }, (_, i) => i)}
                key={(index) => `${index}:${panes().join(",")}:${paneRatios().join(",")}`}
              >
                {(indexItem) => (
                  <PaneDivider
                    index={indexItem()}
                    ratios={paneRatios}
                    width={splitWidth}
                    testID={`split-divider-${indexItem()}`}
                    onRatios={(next) => paneRatios.set(normalizeRatios(next))}
                  />
                )}
              </Each>
            </If>
          </View>

          {/* Editor */}
          <If when={editorPath()}>
            <View
              style={{
                flex: 1,
                flexDirection: "column",
                display: activeTab() === "editor" ? "flex" : "none",
                backgroundColor: colors.bg,
              }}
            >
              <View
                style={{
                  height: 40,
                  flexDirection: "row",
                  alignItems: "center",
                  paddingLeft: 10,
                  paddingRight: 10,
                  borderBottomWidth: 1,
                  borderBottomColor: colors.borderSoft,
                  backgroundColor: colors.panel,
                }}
              >
                <Text style={{ flex: 1, color: colors.text, fontSize: 12, fontFamily: monoFont, numberOfLines: 1 }}>
                  {editorPath()}
                </Text>
                <If when={editorMessage()}>
                  <Text style={{ color: editorMessage() === "已保存" ? colors.green : colors.danger, fontSize: 11, marginRight: 10 }}>
                    {editorMessage()}
                  </Text>
                </If>
                <Text style={{ color: colors.muted, fontSize: 11, marginRight: 10 }}>
                  {editorSize() !== null ? formatSize(editorSize() ?? 0) : ""}
                </Text>
                <Button
                  testID="editor-encoding"
                  onPress={() => encodingOpen.set(true)}
                  style={{ ...secondaryButtonStyle, height: 28, paddingLeft: 8, paddingRight: 8, marginRight: 6 }}
                >
                  <Text style={{ color: colors.muted, fontSize: 10 }}>
                    {encodingLabel(editorEncoding())} · {lineEndingLabel(editorLineEnding())}
                    {editorBom() ? " · BOM" : ""}
                  </Text>
                </Button>
                <Button
                  testID="editor-save"
                  disabled={editorSaving() || !editorDirty()}
                  onPress={() => {
                    void save(false);
                  }}
                  style={{ ...primaryButtonStyle, height: 28, paddingLeft: 10, paddingRight: 10, marginRight: 6 }}
                >
                  <Text style={{ color: "#fff", fontSize: 11, fontWeight: "bold" }}>
                    {editorSaving() ? "保存中…" : "保存"}
                  </Text>
                </Button>
                <Button testID="editor-close" onPress={closeEditor} style={{ ...secondaryButtonStyle, height: 28, paddingLeft: 10, paddingRight: 10 }}>
                  <Text style={{ color: colors.text, fontSize: 11 }}>关闭</Text>
                </Button>
              </View>
              <Editor
                testID="editor-area"
                autoFocus={true}
                value={editorContent()}
                language={languageFor(editorPath() ?? "")}
                style={{ flex: 1 }}
                fontSize={13}
                lineHeight={20}
                softWrap={true}
                onChange={(e) => {
                  editorContent.set(e.value);
                  editorDirty.set(e.value !== editorOrig());
                }}
              />
            </View>
          </If>

          <If when={dropHover()}>
            <View
              style={{
                position: "absolute",
                left: 12,
                right: 12,
                top: 12,
                bottom: 12,
                backgroundColor: "rgba(110, 168, 254, 0.12)",
                borderWidth: 2,
                borderColor: colors.accent,
                borderRadius: 10,
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              <Text style={{ color: colors.accent, fontSize: 14, fontWeight: "bold" }}>
                松开以上传到终端当前目录
              </Text>
            </View>
          </If>
          <If when={dropNotice()}>
            <View
              testID="workspace-drop-notice"
              style={{
                position: "absolute",
                left: 16,
                top: 12,
                paddingLeft: 12,
                paddingRight: 12,
                paddingTop: 7,
                paddingBottom: 7,
                borderRadius: 8,
                backgroundColor: colors.panelAlt,
                borderWidth: 1,
                borderColor: colors.border,
              }}
            >
              <Text style={{ color: colors.text, fontSize: 11 }}>{dropNotice()}</Text>
            </View>
          </If>
        </View>

        {/* File sidebar */}
        <If when={sidebarOpen()}>
          <View
            style={
              compact()
                ? {
                    position: "absolute",
                    left: 0,
                    right: 0,
                    top: 0,
                    bottom: 0,
                    zIndex: 30,
                    flexDirection: "column",
                  }
                : { flexDirection: "column", alignSelf: "stretch" }
            }
          >
            <FilePanel
              hostId={host.id}
              backend={isLocal ? "local" : "sftp"}
              width={compact() ? windowSize().width : 330}
              cwd={activeCwd}
              onOpenFile={(path) => {
                openFile(path);
                if (compact()) sidebarOpen.set(false);
              }}
              onRenamed={handleRenamed}
              onDeleted={handleDeleted}
            />
          </View>
        </If>
      </View>

      {/* Save conflict dialog */}
      <If when={conflict()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) conflict.set(null);
          }}
          style={{
            width: 430,
            margin: "auto",
            backgroundColor: colors.panel,
            borderWidth: 1,
            borderColor: colors.border,
            borderRadius: 12,
            padding: 20,
          }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.amber, fontSize: 15, fontWeight: "bold", marginBottom: 8 }}>
              远端文件已被修改
            </Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
              保存前检测到远端文件的大小或修改时间已变化。请选择如何处理；覆盖会丢弃远端的新内容。
            </Text>
            <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
              <Button testID="conflict-cancel" onPress={() => conflict.set(null)} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
              </Button>
              <Button testID="conflict-reload" onPress={reloadEditor} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>重新加载</Text>
              </Button>
              <Button
                testID="conflict-overwrite"
                onPress={() => {
                  conflict.set(null);
                  void save(true);
                }}
                style={{ ...dangerButtonStyle, backgroundColor: "#4a2027" }}
              >
                <Text style={{ color: "#fff", fontSize: 12 }}>覆盖保存</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>

      {/* Discard unsaved dialog */}
      <If when={discard()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) discard.set(null);
          }}
          style={{
            width: 400,
            margin: "auto",
            backgroundColor: colors.panel,
            borderWidth: 1,
            borderColor: colors.border,
            borderRadius: 12,
            padding: 20,
          }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.text, fontSize: 15, fontWeight: "bold", marginBottom: 8 }}>
              有未保存的修改
            </Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
              {discard()?.kind === "open"
                ? "当前文件尚未保存，继续将打开另一个文件并丢弃这些修改。"
                : discard()?.kind === "back"
                  ? "当前文件尚未保存，返回主机列表会关闭编辑器并丢弃这些修改。"
                  : "当前文件尚未保存，关闭编辑器会丢弃这些修改。"}
            </Text>
            <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
              <Button testID="discard-cancel" onPress={() => discard.set(null)} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
              </Button>
              <Button testID="discard-confirm" onPress={discardAndDo} style={{ ...dangerButtonStyle, backgroundColor: "#4a2027" }}>
                <Text style={{ color: "#fff", fontSize: 12 }}>放弃修改</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>
      <If when={forwardsOpen()}>
        <PortForwardDialog host={host} onClose={() => forwardsOpen.set(false)} />
      </If>
      <If when={encodingOpen()}>
        <EditorEncodingDialog
          encoding={editorEncoding()}
          bom={editorBom()}
          lineEnding={editorLineEnding()}
          onClose={() => encodingOpen.set(false)}
          onApply={(encoding: string, bom: boolean, lineEnding: string) => {
            editorEncoding.set(encoding);
            editorBom.set(encoding === "gbk" ? false : bom);
            editorLineEnding.set(lineEnding);
            editorDirty.set(true);
            encodingOpen.set(false);
          }}
        />
      </If>

    </View>
  );
}
