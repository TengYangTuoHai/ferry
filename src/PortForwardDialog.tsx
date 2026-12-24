import { cleanup, signal, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import type { Host, PortForward } from "./model";
import { errorText } from "./model";
import { colors, dangerButtonStyle, dialogStyle, inputStyle, labelStyle, monoFont, primaryButtonStyle, secondaryButtonStyle } from "./theme";

function parseStrictPort(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const n = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(n) || n < 1 || n > 65535) return null;
  return n;
}

export function PortForwardDialog(props: { host: Host; onClose: () => void }) {
  const host = props.host;
  const forwards = signal<PortForward[]>([]);
  const statuses = signal<Record<string, string>>({});
  const loading = signal(true);
  const error = signal("");
  const notice = signal("");
  const busy = signal(false);
  const editingId = signal<string | null>(null);
  const deleteArmed = signal<string | null>(null);
  const kind = signal<"local" | "remote" | "dynamic">("local");
  const bindHost = signal("127.0.0.1");
  const bindPort = signal("");
  const targetHost = signal("127.0.0.1");
  const targetPort = signal("");

  const refreshStatuses = async (list: PortForward[]) => {
    try {
      const entries = await Promise.all(
        list.map(async (f) => [f.id, await Ferry.tunnelStatus(f.id)] as const),
      );
      const next: Record<string, string> = {};
      for (const [id, st] of entries) next[id] = st;
      statuses.set(next);
    } catch {
      // ignore status refresh errors
    }
  };

  const load = async () => {
    loading.set(true);
    error.set("");
    try {
      const raw = await Ferry.listPortForwards(host.id);
      const list = JSON.parse(raw) as PortForward[];
      forwards.set(list);
      await refreshStatuses(list);
    } catch (e) {
      error.set(errorText(e));
    } finally {
      loading.set(false);
    }
  };

  void load();
  const timer = setInterval(() => {
    const list = forwards();
    if (list.length > 0) void refreshStatuses(list);
  }, 1500);
  cleanup(() => clearInterval(timer));

  const resetForm = () => {
    editingId.set(null);
    kind.set("local");
    bindHost.set("127.0.0.1");
    bindPort.set("");
    targetHost.set("127.0.0.1");
    targetPort.set("");
  };

  const editForward = (f: PortForward) => {
    editingId.set(f.id);
    kind.set(f.kind);
    bindHost.set(f.bindHost);
    bindPort.set(String(f.bindPort));
    targetHost.set(f.targetHost ?? "127.0.0.1");
    targetPort.set(f.targetPort ? String(f.targetPort) : "");
    error.set("");
    notice.set("");
  };

  const save = async () => {
    if (busy()) return;
    error.set("");
    notice.set("");
    const bp = parseStrictPort(bindPort());
    if (bp === null) {
      error.set("监听端口必须是 1–65535 的整数");
      return;
    }
    const k = kind();
    let tp: number | null = null;
    if (k !== "dynamic") {
      if (!targetHost().trim()) {
        error.set("目标主机不能为空");
        return;
      }
      tp = parseStrictPort(targetPort());
      if (tp === null) {
        error.set("目标端口必须是 1–65535 的整数");
        return;
      }
    }
    const prevId = editingId();
    const wasRunning =
      prevId !== null && (statuses()[prevId] === "running" || statuses()[prevId] === "starting");
    busy.set(true);
    try {
      const payload: Record<string, unknown> = {
        hostId: host.id,
        kind: k,
        bindHost: bindHost().trim() || "127.0.0.1",
        bindPort: bp,
        autoStart: false,
      };
      if (prevId) payload.id = prevId;
      if (k !== "dynamic" && tp !== null) {
        payload.targetHost = targetHost().trim();
        payload.targetPort = tp;
      }
      await Ferry.savePortForward(JSON.stringify(payload));
      resetForm();
      deleteArmed.set(null);
      if (wasRunning) {
        notice.set("已保存修改并停止原转发，请按需重新启动");
      }
      await load();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const start = async (f: PortForward) => {
    error.set("");
    notice.set("");
    busy.set(true);
    try {
      await Ferry.startTunnel(f.id);
      notice.set("端口转发已启动");
    } catch (e) {
      error.set(errorText(e));
    } finally {
      await refreshStatuses(forwards());
      busy.set(false);
    }
  };

  const stop = async (f: PortForward) => {
    error.set("");
    busy.set(true);
    try {
      await Ferry.stopTunnel(f.id);
    } catch (e) {
      error.set(errorText(e));
    } finally {
      await refreshStatuses(forwards());
      busy.set(false);
    }
  };

  const remove = async (f: PortForward) => {
    if (deleteArmed() !== f.id) {
      deleteArmed.set(f.id);
      return;
    }
    error.set("");
    busy.set(true);
    try {
      await Ferry.deletePortForward(f.id);
      deleteArmed.set(null);
      if (editingId() === f.id) resetForm();
      await load();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const describe = (f: PortForward) => {
    if (f.kind === "dynamic") {
      return `SOCKS5  ${f.bindHost}:${f.bindPort}`;
    }
    if (f.kind === "remote") {
      return `远端 ${f.bindHost}:${f.bindPort}  →  本地 ${f.targetHost}:${f.targetPort}`;
    }
    return `本地 ${f.bindHost}:${f.bindPort}  →  ${f.targetHost}:${f.targetPort}`;
  };

  const statusColor = (st: string) => {
    if (st === "running") return colors.green;
    if (st === "starting") return colors.amber;
    if (st.startsWith("error")) return colors.danger;
    return colors.muted;
  };

  return (
    <Dialog
      open={true}
      onOpenChange={(e) => {
        if (!e.open) props.onClose();
      }}
      style={dialogStyle(620)}
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
    >
      <View style={{ flexDirection: "column" }}>
        <Text style={{ color: colors.text, fontSize: 17, fontWeight: "bold", marginBottom: 4 }}>
          端口转发 · {host.name}
        </Text>
        <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
          支持本地转发 (-L)、远程转发 (-R) 和动态 SOCKS5 代理 (-D)。转发使用独立 SSH 连接，离开此页面后仍会继续运行直到停止或退出应用。
        </Text>

        <If when={error()}>
          <Text style={{ color: colors.danger, fontSize: 12, marginBottom: 10, backgroundColor: "#2a1519", borderWidth: 1, borderColor: "#54313a", borderRadius: 8, padding: 8 }}>
            {error()}
          </Text>
        </If>
        <If when={notice()}>
          <Text style={{ color: colors.green, fontSize: 12, marginBottom: 10, backgroundColor: "#13231a", borderWidth: 1, borderColor: "#2c5a3d", borderRadius: 8, padding: 8 }}>
            {notice()}
          </Text>
        </If>

        {/* Existing forwards */}
        <View style={{ flexDirection: "column", marginBottom: 14 }}>
          <If when={loading()}>
            <Text style={{ color: colors.muted, fontSize: 12 }}>正在加载…</Text>
          </If>
          <If when={!loading() && forwards().length === 0}>
            <Text style={{ color: colors.faint, fontSize: 12, marginBottom: 6 }}>还没有端口转发</Text>
          </If>
          <Each
            of={forwards()}
            key={(f) => `${f.id}:${f.kind}:${f.bindHost}:${f.bindPort}:${f.targetHost ?? ""}:${f.targetPort ?? 0}:${f.autoStart}`}
          >
            {(item) => {
              const f = item();
              const st = () => statuses()[f.id] ?? "stopped";
              const running = () => st() === "running" || st() === "starting";
              return (
                <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", paddingTop: 6, paddingBottom: 6, borderBottomWidth: 1, borderBottomColor: colors.borderSoft, gap: 8 }}>
                  <View style={{ flex: 1, minWidth: 180, flexDirection: "column" }}>
                    <Text style={{ color: colors.text, fontSize: 12, fontFamily: monoFont }}>{describe(f)}</Text>
                    <Text style={{ color: statusColor(st()), fontSize: 10, marginTop: 2 }}>{st()}</Text>
                  </View>
                  <Button testID={`pf-edit-${f.id}`} onPress={() => editForward(f)} style={{ ...secondaryButtonStyle, height: 26 }}>
                    <Text style={{ color: colors.text, fontSize: 11 }}>编辑</Text>
                  </Button>
                  <If when={running()}>
                    <Button testID={`pf-stop-${f.id}`} disabled={busy()} onPress={() => void stop(f)} style={{ ...secondaryButtonStyle, height: 26 }}>
                      <Text style={{ color: colors.text, fontSize: 11 }}>停止</Text>
                    </Button>
                  </If>
                  <If when={!running()}>
                    <Button testID={`pf-start-${f.id}`} disabled={busy()} onPress={() => void start(f)} style={{ ...primaryButtonStyle, height: 26, paddingLeft: 10, paddingRight: 10 }}>
                      <Text style={{ color: "#fff", fontSize: 11, fontWeight: "bold" }}>启动</Text>
                    </Button>
                  </If>
                  <Button testID={`pf-delete-${f.id}`} disabled={busy()} onPress={() => void remove(f)} style={{ ...dangerButtonStyle, height: 26 }}>
                    <Text style={{ color: colors.danger, fontSize: 11 }}>
                      {deleteArmed() === f.id ? "确认删除" : "删除"}
                    </Text>
                  </Button>
                </View>
              );
            }}
          </Each>
        </View>

        {/* Form */}
        <View style={{ flexDirection: "column", backgroundColor: colors.input, borderRadius: 8, borderWidth: 1, borderColor: colors.border, padding: 12 }}>
          <Text style={{ color: colors.text, fontSize: 12, fontWeight: "bold", marginBottom: 8 }}>
            {editingId() ? "编辑转发" : "新增转发"}
          </Text>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6, marginBottom: 10 }}>
            <Button testID="pf-kind-local" onPress={() => kind.set("local")} style={{ ...secondaryButtonStyle, height: 28, borderColor: kind() === "local" ? colors.accent : colors.border }}>
              <Text style={{ color: kind() === "local" ? colors.accent : colors.text, fontSize: 11 }}>本地 -L</Text>
            </Button>
            <Button testID="pf-kind-remote" onPress={() => kind.set("remote")} style={{ ...secondaryButtonStyle, height: 28, borderColor: kind() === "remote" ? colors.accent : colors.border }}>
              <Text style={{ color: kind() === "remote" ? colors.accent : colors.text, fontSize: 11 }}>远程 -R</Text>
            </Button>
            <Button testID="pf-kind-dynamic" onPress={() => kind.set("dynamic")} style={{ ...secondaryButtonStyle, height: 28, borderColor: kind() === "dynamic" ? colors.accent : colors.border }}>
              <Text style={{ color: kind() === "dynamic" ? colors.accent : colors.text, fontSize: 11 }}>动态 SOCKS5 -D</Text>
            </Button>
          </View>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <View style={{ flex: 1, flexDirection: "column" }}>
              <Text style={labelStyle}>{kind() === "remote" ? "远端监听地址" : "本地监听地址"}</Text>
              <Input testID="pf-bind-host" value={bindHost()} onChange={(e) => bindHost.set(e.value)} placeholder="127.0.0.1" autoCapitalize="none" autoCorrect={false} style={{ ...inputStyle, height: 32, fontSize: 12 }} />
            </View>
            <View style={{ width: 100, flexDirection: "column" }}>
              <Text style={labelStyle}>监听端口</Text>
              <Input testID="pf-bind-port" value={bindPort()} onChange={(e) => bindPort.set(e.value)} placeholder="8080" style={{ ...inputStyle, height: 32, fontSize: 12 }} />
            </View>
          </View>
          <If when={kind() !== "dynamic"}>
            <View style={{ flexDirection: "row", gap: 8, marginTop: 8 }}>
              <View style={{ flex: 1, flexDirection: "column" }}>
                <Text style={labelStyle}>{kind() === "remote" ? "本地目标地址" : "远端目标地址"}</Text>
                <Input testID="pf-target-host" value={targetHost()} onChange={(e) => targetHost.set(e.value)} placeholder="127.0.0.1" autoCapitalize="none" autoCorrect={false} style={{ ...inputStyle, height: 32, fontSize: 12 }} />
              </View>
              <View style={{ width: 100, flexDirection: "column" }}>
                <Text style={labelStyle}>目标端口</Text>
                <Input testID="pf-target-port" value={targetPort()} onChange={(e) => targetPort.set(e.value)} placeholder="80" style={{ ...inputStyle, height: 32, fontSize: 12 }} />
              </View>
            </View>
          </If>
          <If when={editingId() && (statuses()[editingId()!] === "running" || statuses()[editingId()!] === "starting")}>
            <Text style={{ color: colors.amber, fontSize: 11, marginTop: 8 }}>
              此转发正在运行；保存修改后会先停止原隧道，请按需重新启动。
            </Text>
          </If>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8, marginTop: 12 }}>
            <Button testID="pf-save" disabled={busy()} onPress={() => void save()} style={{ ...primaryButtonStyle, height: 30, paddingLeft: 12, paddingRight: 12 }}>
              <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>{editingId() ? "保存修改" : "保存转发"}</Text>
            </Button>
            <If when={editingId()}>
              <Button onPress={resetForm} style={{ ...secondaryButtonStyle, height: 30 }}>
                <Text style={{ color: colors.text, fontSize: 12 }}>取消编辑</Text>
              </Button>
            </If>
            <View style={{ flex: 1 }} />
            <Button testID="pf-close" onPress={props.onClose} style={{ ...secondaryButtonStyle, height: 30 }}>
              <Text style={{ color: colors.text, fontSize: 12 }}>关闭</Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
