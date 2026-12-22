import { computed, effect, safeArea, signal, Storage, Text, View, windowSize } from "nsh";
import { Button, Dialog, Editor } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { Ferry } from "ferry-native";
import type { FileStat, FileText, Host } from "./model";
import { encodingLabel, errorText, formatSize, languageFor, lineEndingLabel } from "./model";
import { colors, dangerButtonStyle, monoFont, primaryButtonStyle, secondaryButtonStyle } from "./theme";
import { FilePanel } from "./FilePanel";
import { EditorEncodingDialog } from "./EditorEncodingDialog";

export function FtpWorkspace(props: { host: Host; onBack: () => void }) {
  const host = props.host;
  const protocolLabel = host.protocol === "ftpsi" ? "FTPS 隐式" : host.protocol === "ftps" ? "FTPS 显式" : "FTP";
  const stateKey = `ferry.ftp.${host.id}`;
  const compact = computed(() => windowSize().width < 700);
  const mobileFiles = signal(false);
  const restored = signal(false);

  const editorPath = signal<string | null>(null);
  const editorContent = signal("");
  const editorOrig = signal("");
  const editorSize = signal<number | null>(null);
  const editorMtime = signal<number | null>(null);
  const editorDirty = signal(false);
  const editorSaving = signal(false);
  const editorMessage = signal("");
  const editorError = signal("");
  const editorEncoding = signal("utf-8");
  const editorBom = signal(false);
  const editorLineEnding = signal("lf");
  const encodingOpen = signal(false);
  const conflict = signal<{ size: number | null; mtime: number | null } | null>(null);
  const discard = signal<
    null | { kind: "close" } | { kind: "back" } | { kind: "open"; path: string }
  >(null);
  let openSeq = 0;

  const doOpen = async (p: string) => {
    const seq = ++openSeq;
    editorError.set("");
    editorMessage.set("");
    try {
      const raw = await Ferry.ftpRead(host.id, p);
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
    } catch (e) {
      if (seq === openSeq) editorError.set(errorText(e));
    }
  };

  const openFile = (full: string) => {
    if (compact()) mobileFiles.set(false);
    // Clicking the open file just activates the editor; it must not reload
    // and silently discard unsaved edits.
    if (editorPath() === full) return;
    if (editorDirty()) {
      discard.set({ kind: "open", path: full });
      return;
    }
    void doOpen(full);
  };

  const save = async (force: boolean) => {
    const p = editorPath();
    if (!p || editorSaving()) return;
    editorSaving.set(true);
    editorMessage.set("");
    try {
      const raw = await Ferry.ftpWrite(
        host.id,
        p,
        editorContent(),
        force ? null : editorMtime(),
        force ? null : editorSize(),
        JSON.stringify({
          encoding: editorEncoding(),
          bom: editorBom(),
          lineEnding: editorLineEnding(),
        }),
      );
      const st = JSON.parse(raw) as FileStat;
      editorSize.set(st.size);
      editorMtime.set(st.mtime);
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

  const forceCloseEditor = () => {
    editorPath.set(null);
    editorContent.set("");
    editorOrig.set("");
    editorDirty.set(false);
    editorMessage.set("");
    editorError.set("");
  };

  const closeEditor = () => {
    if (editorDirty()) {
      discard.set({ kind: "close" });
    } else {
      forceCloseEditor();
    }
  };

  const back = () => {
    if (editorDirty()) {
      discard.set({ kind: "back" });
    } else {
      props.onBack();
    }
  };

  const discardAndDo = () => {
    const pending = discard();
    discard.set(null);
    if (!pending) return;
    if (pending.kind === "open") {
      void doOpen(pending.path);
    } else if (pending.kind === "back") {
      forceCloseEditor();
      props.onBack();
    } else {
      forceCloseEditor();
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

  const handleDeleted = (path: string) => {
    const current = editorPath();
    if (!current) return;
    if (current === path || current.startsWith(path + "/")) {
      forceCloseEditor();
    }
  };

  const restoreState = async () => {
    try {
      const raw = await Storage.getItem(stateKey);
      if (raw) {
        const state = JSON.parse(raw) as { editorPath?: string | null };
        if (state.editorPath) {
          await doOpen(state.editorPath);
        }
      }
    } catch {
      // ignore corrupted state
    } finally {
      restored.set(true);
    }
  };

  void restoreState();
  effect(() => {
    if (!restored()) return;
    void Storage.setItem(stateKey, JSON.stringify({ editorPath: editorPath() }));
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
        <Button testID="ftp-back" onPress={back} style={{ ...secondaryButtonStyle, height: 30, marginRight: 12 }}>
          <Text style={{ color: colors.text, fontSize: 12 }}>← 主机</Text>
        </Button>
        <View style={{ flexDirection: "column", flex: 1 }}>
          <View style={{ flexDirection: "row", alignItems: "center" }}>
            <View style={{ width: 8, height: 8, borderRadius: 4, backgroundColor: colors.green, marginRight: 6 }} />
            <Text style={{ color: colors.text, fontSize: 14, fontWeight: "bold" }}>{host.name}</Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginLeft: 8 }}>
              {protocolLabel} · {host.username}@{host.host}:{host.port}
            </Text>
          </View>
          <Text style={{ color: colors.muted, fontSize: 10, marginTop: 1 }}>
            {protocolLabel} 文件模式（无终端）· 支持上传、下载、拖拽与内置编辑器
          </Text>
        </View>
        <If when={compact()}>
          <Button
            testID="ftp-toggle-files"
            onPress={() => mobileFiles.set(!mobileFiles())}
            style={{ ...secondaryButtonStyle, height: 30 }}
          >
            <Text style={{ color: colors.text, fontSize: 12 }}>{mobileFiles() ? "编辑" : "文件"}</Text>
          </Button>
        </If>
      </View>

      <View style={{ flex: 1, flexDirection: "row" }}>
        {/* Editor / welcome */}
        <View
          style={{
            flex: 1,
            flexDirection: "column",
            minWidth: 0,
            display: compact() && mobileFiles() ? "none" : "flex",
          }}
        >
          <If when={editorError()}>
            <Text style={{ color: colors.danger, fontSize: 11, padding: 8, backgroundColor: "#2a1519" }}>{editorError()}</Text>
          </If>
          <If
            when={editorPath()}
            else={
              <View style={{ flex: 1, alignItems: "center", justifyContent: "center", padding: 24 }}>
                <Text style={{ color: colors.muted, fontSize: 13, marginBottom: 6 }}>选择右侧的文件进行编辑</Text>
                <Text style={{ color: colors.faint, fontSize: 11 }}>
                  拖入文件或目录即可上传；⋯ 可下载、重命名或删除；保存前会检查远端 mtime / 大小冲突
                </Text>
              </View>
            }
          >
            <View style={{ flex: 1, flexDirection: "column" }}>
              <View
                style={{
                  minHeight: 40,
                  flexDirection: "row",
                  flexWrap: "wrap",
                  alignItems: "center",
                  paddingLeft: 10,
                  paddingRight: 10,
                  paddingTop: 4,
                  paddingBottom: 4,
                  gap: 4,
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
                  testID="ftp-editor-encoding"
                  onPress={() => encodingOpen.set(true)}
                  style={{ ...secondaryButtonStyle, height: 28, paddingLeft: 8, paddingRight: 8, marginRight: 6 }}
                >
                  <Text style={{ color: colors.muted, fontSize: 10 }}>
                    {encodingLabel(editorEncoding())} · {lineEndingLabel(editorLineEnding())}
                    {editorBom() ? " · BOM" : ""}
                  </Text>
                </Button>
                <Button
                  testID="ftp-editor-save"
                  disabled={editorSaving() || !editorDirty()}
                  onPress={() => void save(false)}
                  style={{ ...primaryButtonStyle, height: 28, paddingLeft: 10, paddingRight: 10, marginRight: 6 }}
                >
                  <Text style={{ color: "#fff", fontSize: 11, fontWeight: "bold" }}>
                    {editorSaving() ? "保存中…" : "保存"}
                  </Text>
                </Button>
                <Button testID="ftp-editor-close" onPress={closeEditor} style={{ ...secondaryButtonStyle, height: 28, paddingLeft: 10, paddingRight: 10 }}>
                  <Text style={{ color: colors.text, fontSize: 11 }}>关闭</Text>
                </Button>
              </View>
              <Editor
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
        </View>

        <View
          style={{
            width: compact() ? windowSize().width : 380,
            flexDirection: "column",
            alignSelf: "stretch",
            display: compact() && !mobileFiles() ? "none" : "flex",
          }}
        >
          <FilePanel
            hostId={host.id}
            backend="ftp"
            width={compact() ? windowSize().width : 380}
            testPrefix="ftp"
            onOpenFile={openFile}
            onRenamed={handleRenamed}
            onDeleted={handleDeleted}
          />
        </View>
      </View>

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

      {/* Save conflict */}
      <If when={conflict()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) conflict.set(null);
          }}
          style={{ width: 430, margin: "auto", backgroundColor: colors.panel, borderWidth: 1, borderColor: colors.border, borderRadius: 12, padding: 20 }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.amber, fontSize: 15, fontWeight: "bold", marginBottom: 8 }}>远端文件已被修改</Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
              保存前检测到远端文件的大小或修改时间已变化。请选择如何处理；覆盖会丢弃远端的新内容。
            </Text>
            <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
              <Button onPress={() => conflict.set(null)} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
              </Button>
              <Button
                onPress={() => {
                  conflict.set(null);
                  const p = editorPath();
                  if (p) void doOpen(p);
                }}
                style={secondaryButtonStyle}
              >
                <Text style={{ color: colors.text, fontSize: 12 }}>重新加载</Text>
              </Button>
              <Button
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

      {/* Discard */}
      <If when={discard()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) discard.set(null);
          }}
          style={{ width: 400, margin: "auto", backgroundColor: colors.panel, borderWidth: 1, borderColor: colors.border, borderRadius: 12, padding: 20 }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.text, fontSize: 15, fontWeight: "bold", marginBottom: 8 }}>有未保存的修改</Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
              {discard()?.kind === "open"
                ? "当前文件尚未保存，继续将打开另一个文件并丢弃这些修改。"
                : discard()?.kind === "back"
                  ? "当前文件尚未保存，返回主机列表会关闭编辑器并丢弃这些修改。"
                  : "当前文件尚未保存，关闭编辑器会丢弃这些修改。"}
            </Text>
            <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
              <Button testID="ftp-discard-cancel" onPress={() => discard.set(null)} style={secondaryButtonStyle}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
              </Button>
              <Button
                testID="ftp-discard-confirm"
                onPress={discardAndDo}
                style={{ ...dangerButtonStyle, backgroundColor: "#4a2027" }}
              >
                <Text style={{ color: "#fff", fontSize: 12 }}>放弃修改</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>
    </View>
  );
}
