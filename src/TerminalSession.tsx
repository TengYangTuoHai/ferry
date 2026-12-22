import { cleanup, effect, signal, Clipboard, openUrl, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { FerryTerminal, LocalSession, SshSession } from "ferry-native";
import type { FerryTerminalRef } from "ferry-native";
import type { Host, HostKeyInfo } from "./model";
import { errorText, hostKeyFromError } from "./model";
import { colors, inputStyle, secondaryButtonStyle } from "./theme";

export type ConnState = "connecting" | "connected" | "error" | "closed";

export interface SessionEntry {
  id: string;
  control: { reconnect?: () => void };
}

export interface SessionInfo {
  state: ConnState;
  error: string;
  title: string;
  cwd: string | null;
}

export function TerminalSessionView(props: {
  host: Host;
  isLocal: boolean;
  entry: SessionEntry;
  visible: boolean;
  active: boolean;
  findVisible: boolean;
  paneFlex?: number;
  onCloseFind: () => void;
  onFocusPane: () => void;
  onInfo: (patch: Partial<SessionInfo>) => void;
}) {
  const host = props.host;
  const isLocal = props.isLocal;

  const connState = signal<ConnState>("connecting");
  const connError = signal("");
  const sessionTitle = signal("");
  const cwd = signal<string | null>(null);
  const keyPrompt = signal<HostKeyInfo | null>(null);
  const findQuery = signal("");
  const findCount = signal(0);
  const findCurrent = signal(-1);

  let session: SshSession | LocalSession | null = null;
  let termRef: FerryTerminalRef | null = null;
  let pendingTerm: string[] = [];
  let lastCols = 100;
  let lastRows = 30;
  let connectSeq = 0;
  let connectStarted = false;

  const report = (patch: Partial<SessionInfo>) => props.onInfo(patch);

  const setConn = (state: ConnState, error: string) => {
    connState.set(state);
    connError.set(error);
    report({ state, error });
  };

  const writeTerm = (chunk: string) => {
    if (termRef) {
      termRef.write(chunk);
    } else {
      pendingTerm.push(chunk);
      if (pendingTerm.length > 512) pendingTerm.shift();
    }
  };

  const resetTerm = () => {
    pendingTerm = [];
    if (termRef) termRef.reset();
  };

  const connect = async (trust: string) => {
    const seq = ++connectSeq;
    // Drop any previous live session so its PTY/SSH channel and callbacks
    // cannot keep writing into the new connection's terminal.
    const previous = session;
    session = null;
    if (previous) previous.close();
    setConn("connecting", "");
    keyPrompt.set(null);
    try {
      const attachId = termRef ? await termRef.terminalId() : 0;
      if (seq !== connectSeq) return;
      const s = isLocal
        ? await LocalSession.connect(lastCols, lastRows, "", attachId)
        : await SshSession.connect(host.id, lastCols, lastRows, trust, attachId);
      if (seq !== connectSeq) {
        s.close();
        return;
      }
      session = s;
      setConn("connected", "");
      s.onData((chunk) => {
        if (seq !== connectSeq) return;
        writeTerm(chunk);
      });
      s.onCwd((dir) => {
        if (seq !== connectSeq || !dir) return;
        cwd.set(dir);
        report({ cwd: dir });
      });
      s.onTitle((title) => {
        if (seq !== connectSeq || !title) return;
        sessionTitle.set(title);
        report({ title });
      });
      s.onExit((raw) => {
        if (seq !== connectSeq) return;
        let code: number | null = null;
        let err: string | null = null;
        try {
          const parsed = JSON.parse(raw) as { code: number | null; error: string | null };
          code = parsed.code;
          err = parsed.error;
        } catch {
          // ignore malformed exit payload
        }
        if (err) setConn("closed", err);
        else if (code !== null && code !== undefined) setConn("closed", `远程 shell 已退出（退出码 ${code}）`);
        else setConn("closed", "远程 shell 已结束");
        session = null;
      });
      s.resize(lastCols, lastRows);
      if (props.active) termRef?.focus();
    } catch (e) {
      if (seq !== connectSeq) return;
      const info = hostKeyFromError(e);
      if (info) {
        setConn("error", "远程主机指纹已变化，连接已阻断。请核对指纹后再决定是否继续。");
        keyPrompt.set(info);
      } else {
        setConn("error", errorText(e));
      }
    }
  };

  const reconnectStrict = () => {
    resetTerm();
    void connect("strict");
  };
  props.entry.control.reconnect = reconnectStrict;

  cleanup(() => {
    connectSeq++;
    session?.close();
    session = null;
    if (props.entry.control.reconnect === reconnectStrict) {
      props.entry.control.reconnect = undefined;
    }
  });

  // Focus the terminal when its tab becomes active.
  effect(() => {
    if (props.active && termRef) {
      termRef.focus();
    }
  });

  return (
    <View
      style={{
        flex: props.paneFlex ?? 1,
        flexDirection: "column",
        display: props.visible ? "flex" : "none",
        backgroundColor: colors.terminalBg,
      }}
    >
      <If when={props.findVisible}>
        <View
          style={{
            height: 42,
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingLeft: 12,
            paddingRight: 12,
            backgroundColor: colors.panel,
            borderBottomWidth: 1,
            borderBottomColor: colors.borderSoft,
          }}
        >
          <Input
            testID="find-input"
            value={findQuery()}
            onChange={(e) => findQuery.set(e.value)}
            onSubmit={() => termRef?.searchNext(false)}
            placeholder="在终端中查找"
            autoCapitalize="none"
            autoCorrect={false}
            style={{ ...inputStyle, width: 260, height: 30, fontSize: 12 }}
          />
          <Text testID="find-count" style={{ color: colors.muted, fontSize: 11, width: 56 }}>
            {findQuery().trim() ? `${findCurrent() >= 0 ? findCurrent() + 1 : 0}/${findCount()}` : ""}
          </Text>
          <Button testID="find-prev" onPress={() => termRef?.searchNext(true)} style={{ ...secondaryButtonStyle, height: 28 }}>
            <Text style={{ color: colors.text, fontSize: 11 }}>上一个</Text>
          </Button>
          <Button testID="find-next" onPress={() => termRef?.searchNext(false)} style={{ ...secondaryButtonStyle, height: 28 }}>
            <Text style={{ color: colors.text, fontSize: 11 }}>下一个</Text>
          </Button>
          <View style={{ flex: 1 }} />
          <Button
            testID="find-close"
            onPress={() => {
              props.onCloseFind();
              findQuery.set("");
              findCount.set(0);
              findCurrent.set(-1);
            }}
            style={{ ...secondaryButtonStyle, height: 28 }}
          >
            <Text style={{ color: colors.text, fontSize: 11 }}>关闭</Text>
          </Button>
        </View>
      </If>

      <FerryTerminal
        ref={(r) => {
          termRef = r;
          if (pendingTerm.length > 0) {
            const buffered = pendingTerm;
            pendingTerm = [];
            for (const chunk of buffered) r.write(chunk);
          }
          if (session) {
            session.resize(lastCols, lastRows);
            if (props.active) r.focus();
          }
          if (!connectStarted) {
            connectStarted = true;
            void connect("strict");
          }
        }}
        testID="terminal-view"
        style={{ flex: 1 }}
        fontSize={13}
        lineHeight={18}
        paddingX={8}
        paddingY={6}
        onInput={(e) => {
          session?.write(e.data);
        }}
        onResize={(e) => {
          lastCols = e.cols;
          lastRows = e.rows;
          session?.resize(e.cols, e.rows);
        }}
        onCopy={(e) => {
          void Clipboard.writeText(e.text);
        }}
        search={props.findVisible && findQuery().trim() ? findQuery() : null}
        onSearchResults={(e) => {
          setTimeout(() => {
            findCount.set(e.count);
            findCurrent.set(e.current);
          }, 0);
        }}
        onOpenLink={(e) => {
          openUrl(e.url).catch(() => {});
        }}
        onActivate={() => props.onFocusPane()}
      />

      {/* Host key changed dialog */}
      <If when={keyPrompt()}>
        {(infoAccessor) => {
          const info = infoAccessor();
          return (
            <Dialog
              open={true}
              onOpenChange={(e) => {
                if (!e.open) keyPrompt.set(null);
              }}
              style={{
                width: 500,
                margin: "auto",
                backgroundColor: colors.panel,
                borderWidth: 1,
                borderColor: "#7a3b46",
                borderRadius: 12,
                padding: 20,
              }}
              backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.6)" }}
            >
              <View style={{ flexDirection: "column" }}>
                <Text style={{ color: colors.danger, fontSize: 16, fontWeight: "bold", marginBottom: 8 }}>
                  主机指纹已变化
                </Text>
                <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 12 }}>
                  {info.host}:{info.port} 返回的主机密钥与之前保存的不一致。这可能是服务器重装，也可能是中间人攻击。请核对指纹后再继续。
                </Text>
                <View
                  style={{
                    backgroundColor: colors.input,
                    borderRadius: 8,
                    padding: 12,
                    marginBottom: 14,
                    borderWidth: 1,
                    borderColor: colors.border,
                  }}
                >
                  <Text style={{ color: colors.muted, fontSize: 10, marginBottom: 4 }}>之前保存的指纹</Text>
                  <Text style={{ color: colors.text, fontSize: 11, fontFamily: "monospace", marginBottom: 10, numberOfLines: 2 }}>
                    {info.oldFingerprint ?? "（无）"}
                  </Text>
                  <Text style={{ color: colors.muted, fontSize: 10, marginBottom: 4 }}>本次收到的指纹</Text>
                  <Text style={{ color: colors.text, fontSize: 11, fontFamily: "monospace", numberOfLines: 2 }}>
                    {info.newFingerprint ?? info.fingerprint}
                  </Text>
                </View>
                <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
                  <Button testID="hostkey-cancel" onPress={() => keyPrompt.set(null)} style={secondaryButtonStyle}>
                    <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
                  </Button>
                  <Button
                    testID="hostkey-once"
                    onPress={() => {
                      resetTerm();
                      void connect("once");
                    }}
                    style={secondaryButtonStyle}
                  >
                    <Text style={{ color: colors.text, fontSize: 12 }}>仅本次继续</Text>
                  </Button>
                  <Button
                    testID="hostkey-update"
                    onPress={() => {
                      resetTerm();
                      void connect("update");
                    }}
                    style={{ ...secondaryButtonStyle, backgroundColor: "#4a2027", borderColor: "#7a3b46" }}
                  >
                    <Text style={{ color: "#fff", fontSize: 12 }}>更新并继续</Text>
                  </Button>
                </View>
              </View>
            </Dialog>
          );
        }}
      </If>
    </View>
  );
}
