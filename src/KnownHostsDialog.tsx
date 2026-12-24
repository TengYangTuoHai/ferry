import { Clipboard, computed, signal, Scroll, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import { errorText } from "./model";
import { colors, dangerButtonStyle, dialogStyle, inputStyle, monoFont, secondaryButtonStyle } from "./theme";

export interface KnownHost {
  host: string;
  port: number;
  keyType: string;
  publicKey: string;
  fingerprint: string;
  updatedAt: number;
}

function keyOf(k: KnownHost): string {
  return `${k.host}-${k.port}`;
}

function formatTime(secs: number): string {
  if (!Number.isFinite(secs) || secs <= 0) return "未知时间";
  return new Date(secs * 1000).toLocaleString();
}

/** Lists trusted host keys and lets the user forget one (forcing TOFU again). */
export function KnownHostsDialog(props: { onClose: () => void }) {
  const rows = signal<KnownHost[]>([]);
  const loading = signal(true);
  const busy = signal(false);
  const error = signal("");
  const armed = signal("");
  const query = signal("");
  const copied = signal("");

  const filtered = computed(() => {
    const q = query().trim().toLowerCase();
    if (!q) return rows();
    return rows().filter(
      (r) =>
        r.host.toLowerCase().includes(q) ||
        String(r.port).includes(q) ||
        r.keyType.toLowerCase().includes(q) ||
        r.fingerprint.toLowerCase().includes(q),
    );
  });

  const load = async () => {
    loading.set(true);
    error.set("");
    armed.set("");
    try {
      const raw = await Ferry.listKnownHosts();
      rows.set(JSON.parse(raw) as KnownHost[]);
    } catch (e) {
      error.set(errorText(e));
    } finally {
      loading.set(false);
    }
  };
  void load();

  const copyFingerprint = async (item: KnownHost) => {
    try {
      await Clipboard.writeText(item.fingerprint);
      const key = keyOf(item);
      copied.set(key);
      setTimeout(() => {
        if (copied() === key) copied.set("");
      }, 1800);
    } catch (e) {
      error.set(errorText(e));
    }
  };

  const remove = async (item: KnownHost) => {
    const key = keyOf(item);
    if (armed() !== key) {
      armed.set(key);
      return;
    }
    if (busy()) return;
    busy.set(true);
    error.set("");
    try {
      await Ferry.deleteKnownHost(item.host, item.port);
      armed.set("");
      await load();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  return (
    <Dialog
      open={true}
      onOpenChange={(e) => {
        if (!e.open) props.onClose();
      }}
      style={{
        ...dialogStyle(640),
        maxHeight: 620,
        flexDirection: "column",
      }}
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
    >
      <View style={{ flexDirection: "column" }}>
        <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 4 }}>
          <Text style={{ color: colors.text, fontSize: 17, fontWeight: "bold", flex: 1 }}>
            已信任的主机指纹
          </Text>
          <Button
            testID="known-hosts-refresh"
            onPress={() => void load()}
            style={{ ...secondaryButtonStyle, height: 28 }}
          >
            <Text style={{ color: colors.text, fontSize: 11 }}>刷新</Text>
          </Button>
        </View>
        <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 10 }}>
          首次连接采用 TOFU 记录指纹；指纹变化时会阻断连接并询问。删除后，下次连接会重新记录该主机的密钥。
        </Text>
        <Text style={{ color: colors.faint, fontSize: 11, marginBottom: 10 }}>
          删除仅影响本机记录，不会自动移除其他设备上的指纹。
        </Text>

        <If when={rows().length > 0}>
          <View style={{ marginBottom: 10 }}>
            <Input
              testID="known-hosts-search"
              value={query()}
              onChange={(e) => query.set(e.value)}
              placeholder="筛选主机、端口、密钥类型或指纹…"
              autoCapitalize="none"
              autoCorrect={false}
              style={{ ...inputStyle, height: 32, fontSize: 12 }}
            />
          </View>
        </If>

        <If when={error()}>
          <Text
            style={{
              color: colors.danger,
              fontSize: 12,
              marginBottom: 10,
              backgroundColor: "#2a1519",
              borderWidth: 1,
              borderColor: "#54313a",
              borderRadius: 8,
              padding: 8,
            }}
          >
            {error()}
          </Text>
        </If>

        <If when={loading() && rows().length === 0}>
          <Text style={{ color: colors.muted, fontSize: 12, paddingTop: 8, paddingBottom: 8 }}>
            正在读取主机指纹…
          </Text>
        </If>

        <If when={!loading() && rows().length === 0}>
          <Text style={{ color: colors.faint, fontSize: 12, paddingTop: 12, paddingBottom: 12 }}>
            尚未记录任何主机指纹。连接一台 SSH 主机后，这里会列出它的 SHA-256 指纹。
          </Text>
        </If>

        <If when={rows().length > 0 && filtered().length === 0}>
          <Text style={{ color: colors.faint, fontSize: 12, paddingTop: 12, paddingBottom: 12 }}>
            没有匹配 “{query().trim()}” 的主机指纹。
          </Text>
        </If>

        <If when={filtered().length > 0}>
          <Scroll style={{ maxHeight: 340 }}>
            <View style={{ flexDirection: "column", gap: 8 }}>
              <Each of={filtered()} key={(item) => `${keyOf(item)}:${item.fingerprint}:${item.updatedAt}`}>
                {(item) => {
                  const host = item();
                  const key = keyOf(host);
                  return (
                    <View
                      testID={`known-host-${key}`}
                      style={{
                        backgroundColor: colors.bg,
                        borderWidth: 1,
                        borderColor: armed() === key ? "#7a3b46" : colors.borderSoft,
                        borderRadius: 8,
                        padding: 10,
                        flexDirection: "column",
                      }}
                    >
                      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6, marginBottom: 4 }}>
                        <Text style={{ color: colors.text, fontSize: 13, fontWeight: "bold", flex: 1, minWidth: 140, numberOfLines: 1 }}>
                          {host.host}:{host.port}
                        </Text>
                        <Text style={{ color: colors.faint, fontSize: 10 }}>
                          {host.keyType}
                        </Text>
                        <Button
                          testID={`known-host-copy-${key}`}
                          onPress={() => void copyFingerprint(host)}
                          style={{ ...secondaryButtonStyle, height: 26, paddingLeft: 8, paddingRight: 8 }}
                        >
                          <Text style={{ color: copied() === key ? colors.green : colors.accent, fontSize: 10 }}>
                            {copied() === key ? "已复制" : "复制"}
                          </Text>
                        </Button>
                        <Button
                          testID={`known-host-delete-${key}`}
                          disabled={busy()}
                          onPress={() => void remove(host)}
                          style={{ ...dangerButtonStyle, height: 26, paddingLeft: 8, paddingRight: 8 }}
                        >
                          <Text style={{ color: colors.danger, fontSize: 10 }}>
                            {armed() === key ? "再次点击确认删除" : "删除"}
                          </Text>
                        </Button>
                      </View>
                      <Text
                        style={{
                          color: colors.muted,
                          fontSize: 11,
                          fontFamily: monoFont,
                          numberOfLines: 2,
                          marginBottom: 4,
                        }}
                      >
                        {host.fingerprint}
                      </Text>
                      <Text style={{ color: colors.faint, fontSize: 10 }}>
                        记录于 {formatTime(host.updatedAt)}
                      </Text>
                    </View>
                  );
                }}
              </Each>
            </View>
          </Scroll>
        </If>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", marginTop: 14 }}>
          <Button testID="known-hosts-close" onPress={props.onClose} style={secondaryButtonStyle}>
            <Text style={{ color: colors.text, fontSize: 12 }}>关闭</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
