import { signal, Scroll, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import { errorText } from "./model";
import { colors, inputStyle, monoFont, primaryButtonStyle, secondaryButtonStyle } from "./theme";

interface PreviewHost {
  name: string;
  host: string;
  port: number;
  username: string;
  authMethod: string;
  hasKey: boolean;
  jump: string[];
  forwards: number;
}

interface ImportPreview {
  configPath: string;
  knownHostsPath: string;
  hosts: PreviewHost[];
  knownHosts: number;
  forwards: number;
  warnings: string[];
}

interface ImportResult {
  imported: number;
  skipped: number;
  forwards: number;
  knownHosts: number;
  warnings: string[];
}

export function SshImportDialog(props: { onClose: () => void; onImported: () => void }) {
  const configPath = signal("~/.ssh/config");
  const knownHostsPath = signal("~/.ssh/known_hosts");
  const importHosts = signal(true);
  const importKnown = signal(true);
  const previewData = signal<ImportPreview | null>(null);
  const result = signal<ImportResult | null>(null);
  const loading = signal(false);
  const busy = signal(false);
  const error = signal("");

  const payload = () =>
    JSON.stringify({
      configPath: configPath().trim(),
      knownHostsPath: knownHostsPath().trim(),
      importHosts: importHosts(),
      importKnownHosts: importKnown(),
    });

  const loadPreview = async () => {
    loading.set(true);
    error.set("");
    result.set(null);
    try {
      const raw = await Ferry.sshImportPreview(payload());
      previewData.set(JSON.parse(raw) as ImportPreview);
    } catch (e) {
      error.set(errorText(e));
    } finally {
      loading.set(false);
    }
  };

  void loadPreview();

  const apply = async () => {
    if (busy()) return;
    busy.set(true);
    error.set("");
    try {
      const raw = await Ferry.sshImportApply(payload());
      const parsed = JSON.parse(raw) as ImportResult;
      result.set(parsed);
      props.onImported();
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
        width: 640,
        margin: "auto",
        backgroundColor: colors.panel,
        borderWidth: 1,
        borderColor: colors.border,
        borderRadius: 12,
        padding: 20,
        flexDirection: "column",
      }}
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
    >
      <View style={{ flexDirection: "column" }}>
        <Text style={{ color: colors.text, fontSize: 17, fontWeight: "bold", marginBottom: 4 }}>
          导入 OpenSSH 配置
        </Text>
        <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
          读取 SSH config 的 Host / HostName / User / Port / IdentityFile / ProxyJump 与端口转发，并可导入 known_hosts。
        </Text>

        <View style={{ flexDirection: "column", gap: 8, marginBottom: 12 }}>
          <View style={{ flexDirection: "row", alignItems: "center" }}>
            <Text style={{ width: 90, color: colors.muted, fontSize: 12 }}>config 路径</Text>
            <View style={{ flex: 1 }}>
              <Input
                testID="ssh-import-config-path"
                value={configPath()}
                onChange={(e) => configPath.set(e.value)}
                placeholder="~/.ssh/config"
                style={{ ...inputStyle, height: 32, fontSize: 12 }}
              />
            </View>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center" }}>
            <Text style={{ width: 90, color: colors.muted, fontSize: 12 }}>known_hosts</Text>
            <View style={{ flex: 1 }}>
              <Input
                testID="ssh-import-known-path"
                value={knownHostsPath()}
                onChange={(e) => knownHostsPath.set(e.value)}
                placeholder="~/.ssh/known_hosts"
                style={{ ...inputStyle, height: 32, fontSize: 12 }}
              />
            </View>
          </View>
        </View>

        <View style={{ flexDirection: "row", gap: 8, marginBottom: 12 }}>
          <Button
            testID="ssh-import-toggle-hosts"
            onPress={() => importHosts.set(!importHosts())}
            style={{
              ...secondaryButtonStyle,
              height: 28,
              borderColor: importHosts() ? colors.accent : colors.border,
            }}
          >
            <Text style={{ color: importHosts() ? colors.accent : colors.muted, fontSize: 11 }}>
              {importHosts() ? "✓ " : ""}导入主机与转发
            </Text>
          </Button>
          <Button
            testID="ssh-import-toggle-known"
            onPress={() => importKnown.set(!importKnown())}
            style={{
              ...secondaryButtonStyle,
              height: 28,
              borderColor: importKnown() ? colors.accent : colors.border,
            }}
          >
            <Text style={{ color: importKnown() ? colors.accent : colors.muted, fontSize: 11 }}>
              {importKnown() ? "✓ " : ""}导入 known_hosts
            </Text>
          </Button>
          <View style={{ flex: 1 }} />
          <Button
            testID="ssh-import-preview"
            onPress={() => void loadPreview()}
            style={{ ...secondaryButtonStyle, height: 28 }}
          >
            <Text style={{ color: colors.text, fontSize: 11 }}>{loading() ? "预览中…" : "重新预览"}</Text>
          </Button>
        </View>

        <If when={error()}>
          <Text style={{ color: colors.danger, fontSize: 11, marginBottom: 8 }}>{error()}</Text>
        </If>

        <If when={previewData()}>
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 6 }}>
              {previewData()?.hosts.length ?? 0} 台主机 · {previewData()?.forwards ?? 0} 个端口转发 ·{" "}
              {previewData()?.knownHosts ?? 0} 条 known_hosts
            </Text>
            <Scroll style={{ height: 300 }}>
              <View style={{ flexDirection: "column", gap: 4 }}>
                <Each of={previewData()?.hosts ?? []} key={(h) => `${h.name}:${h.host}:${h.port}:${h.username}`}>
                  {(item) => {
                    const host = item();
                    return (
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          backgroundColor: colors.bg,
                          borderWidth: 1,
                          borderColor: colors.borderSoft,
                          borderRadius: 6,
                          paddingLeft: 8,
                          paddingRight: 8,
                          paddingTop: 6,
                          paddingBottom: 6,
                        }}
                      >
                        <View style={{ flex: 1, flexDirection: "column" }}>
                          <Text style={{ color: colors.text, fontSize: 12, fontWeight: "bold" }}>{host.name}</Text>
                          <Text style={{ color: colors.muted, fontSize: 10, fontFamily: monoFont }}>
                            {host.username}@{host.host}:{host.port}
                          </Text>
                        </View>
                        <View style={{ flexDirection: "row", gap: 6, alignItems: "center" }}>
                          <If when={host.jump.length > 0}>
                            <Text style={{ color: colors.green, fontSize: 10 }}>跳板 {host.jump.length}</Text>
                          </If>
                          <If when={host.forwards > 0}>
                            <Text style={{ color: colors.amber, fontSize: 10 }}>转发 {host.forwards}</Text>
                          </If>
                          <Text style={{ color: host.authMethod === "password" ? colors.muted : colors.accent, fontSize: 10 }}>
                            {host.authMethod === "agent" ? "Agent" : host.hasKey ? "私钥" : "密码"}
                          </Text>
                        </View>
                      </View>
                    );
                  }}
                </Each>
                <If when={(previewData()?.hosts.length ?? 0) === 0}>
                  <Text style={{ color: colors.faint, fontSize: 12, padding: 12 }}>未解析到可导入的主机</Text>
                </If>
              </View>
            </Scroll>

            <If when={(previewData()?.warnings.length ?? 0) > 0}>
              <View style={{ marginTop: 8, maxHeight: 80, overflow: "hidden" }}>
                <Text style={{ color: colors.amber, fontSize: 10, marginBottom: 2 }}>注意事项</Text>
                <Scroll style={{ height: 64 }}>
                  <View style={{ flexDirection: "column", gap: 2 }}>
                    <Each of={previewData()?.warnings ?? []} key="index">
                      {(item) => <Text style={{ color: colors.muted, fontSize: 10 }}>{item()}</Text>}
                    </Each>
                  </View>
                </Scroll>
              </View>
            </If>
          </View>
        </If>

        <If when={result()}>
          <View
            testID="ssh-import-result"
            style={{
              marginTop: 10,
              padding: 10,
              borderRadius: 8,
              backgroundColor: "#14251b",
              borderWidth: 1,
              borderColor: "#24402e",
              flexDirection: "column",
            }}
          >
            <Text style={{ color: colors.green, fontSize: 12, fontWeight: "bold" }}>
              已导入 {result()?.imported ?? 0} 台主机、{result()?.forwards ?? 0} 个转发、{result()?.knownHosts ?? 0} 条 known_hosts
              {(result()?.skipped ?? 0) > 0 ? `，跳过 ${result()?.skipped} 台已存在主机` : ""}
            </Text>
            <If when={(result()?.warnings.length ?? 0) > 0}>
              <Text style={{ color: colors.muted, fontSize: 10, marginTop: 4 }}>
                {result()?.warnings.slice(0, 2).join("；")}
              </Text>
            </If>
          </View>
        </If>

        <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end", marginTop: 14 }}>
          <Button onPress={props.onClose} style={secondaryButtonStyle}>
            <Text style={{ color: colors.text, fontSize: 12 }}>{result() ? "完成" : "取消"}</Text>
          </Button>
          <If when={!result()}>
            <Button
              testID="ssh-import-apply"
              disabled={busy() || !previewData()}
              onPress={() => void apply()}
              style={primaryButtonStyle}
            >
              <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>
                {busy() ? "导入中…" : "导入"}
              </Text>
            </Button>
          </If>
        </View>
      </View>
    </Dialog>
  );
}
