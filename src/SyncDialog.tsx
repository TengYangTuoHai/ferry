import { Clipboard, signal, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import { errorText } from "./model";
import { colors, dangerButtonStyle, dialogStyle, inputStyle, labelStyle, monoFont, primaryButtonStyle, secondaryButtonStyle } from "./theme";

interface SyncStatus {
  configured: boolean;
  url: string;
  username: string;
  vaultId: string;
  deviceId: string;
  lastSync: string;
}

export function SyncDialog(props: { onClose: () => void; onSynced: () => void }) {
  const status = signal<SyncStatus | null>(null);
  const loading = signal(true);
  const busy = signal(false);
  const error = signal("");
  const notice = signal("");
  const resetArmed = signal(false);
  const vaultCopied = signal(false);

  const copyVaultId = async () => {
    const id = status()?.vaultId;
    if (!id) return;
    try {
      await Clipboard.writeText(id);
      vaultCopied.set(true);
      setTimeout(() => vaultCopied.set(false), 1800);
    } catch (e) {
      error.set(errorText(e));
    }
  };

  const url = signal("");
  const username = signal("");
  const password = signal("");
  const passphrase = signal("");
  const vaultId = signal("");
  const mode = signal<"create" | "join">("create");

  const refreshStatus = async () => {
    try {
      const raw = await Ferry.syncStatus();
      const st = JSON.parse(raw) as SyncStatus;
      status.set(st);
      if (st.configured) {
        url.set(st.url);
        username.set(st.username);
        vaultId.set(st.vaultId);
      }
    } catch (e) {
      error.set(errorText(e));
    } finally {
      loading.set(false);
    }
  };
  void refreshStatus();

  const setup = async () => {
    if (busy()) return;
    error.set("");
    notice.set("");
    if (!url().trim()) {
      error.set("请填写 WebDAV 地址");
      return;
    }
    if (!passphrase().trim()) {
      error.set("请填写保险库主口令");
      return;
    }
    if (mode() === "join" && !vaultId().trim()) {
      error.set("加入现有保险库需要填写 Vault ID");
      return;
    }
    busy.set(true);
    try {
      const payload: Record<string, unknown> = {
        url: url().trim(),
        username: username(),
        password: password(),
        passphrase: passphrase(),
        mode: mode(),
      };
      if (vaultId().trim()) payload.vaultId = vaultId().trim();
      const raw = await Ferry.syncSetup(JSON.stringify(payload));
      const summary = JSON.parse(raw) as { pulled: number; pushed: number; warnings?: string[] };
      passphrase.set("");
      notice.set(`同步完成：拉取 ${summary.pulled} 个分段，推送 ${summary.pushed} 个分段`);
      await refreshStatus();
      props.onSynced();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const syncNow = async () => {
    if (busy()) return;
    error.set("");
    notice.set("");
    busy.set(true);
    try {
      const raw = await Ferry.syncNow();
      const summary = JSON.parse(raw) as { pulled: number; pushed: number; warnings?: string[] };
      let msg = `同步完成：拉取 ${summary.pulled} 个分段，推送 ${summary.pushed} 个分段`;
      if (summary.warnings && summary.warnings.length > 0) {
        msg += `；警告：${summary.warnings.slice(0, 3).join("；")}`;
      }
      notice.set(msg);
      await refreshStatus();
      props.onSynced();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const resetLocal = async () => {
    if (!resetArmed()) {
      resetArmed.set(true);
      return;
    }
    if (busy()) return;
    busy.set(true);
    error.set("");
    notice.set("");
    try {
      await Ferry.syncReset();
      resetArmed.set(false);
      await refreshStatus();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const formatTime = (secs: string) => {
    const n = Number.parseInt(secs, 10);
    if (!Number.isFinite(n) || n <= 0) return "从未同步";
    return new Date(n * 1000).toLocaleString();
  };

  return (
    <Dialog
      open={true}
      onOpenChange={(e) => {
        if (!e.open) props.onClose();
      }}
      style={dialogStyle(580)}
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
    >
      <View style={{ flexDirection: "column" }}>
        <Text style={{ color: colors.text, fontSize: 17, fontWeight: "bold", marginBottom: 4 }}>
          WebDAV 同步（端到端加密）
        </Text>
        <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 14 }}>
          主机、凭据、跳板机、端口转发与 known_hosts 会加密后同步到你的 WebDAV；服务端只能看到密文、设备目录和分段序号。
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

        <If when={loading()}>
          <Text style={{ color: colors.muted, fontSize: 12 }}>正在读取同步状态…</Text>
        </If>

        <If when={!loading() && status()?.configured}>
          <View style={{ flexDirection: "column", backgroundColor: colors.input, borderRadius: 8, borderWidth: 1, borderColor: colors.border, padding: 12, marginBottom: 14 }}>
            <Text style={{ color: colors.text, fontSize: 12, fontWeight: "bold", marginBottom: 8 }}>已配置</Text>
            <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 4, numberOfLines: 1 }}>
              WebDAV：{status()?.url}（{status()?.username || "无用户名"}）
            </Text>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, marginBottom: 4 }}>
              <Text style={{ color: colors.muted, fontSize: 11, fontFamily: monoFont, flex: 1, numberOfLines: 1 }}>
                Vault ID：{status()?.vaultId}
              </Text>
              <Button
                testID="sync-copy-vault-id"
                onPress={() => void copyVaultId()}
                style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
              >
                <Text style={{ color: vaultCopied() ? colors.green : colors.accent, fontSize: 10 }}>
                  {vaultCopied() ? "已复制" : "复制"}
                </Text>
              </Button>
            </View>
            <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 4 }}>
              Device ID：{status()?.deviceId}
            </Text>
            <Text style={{ color: colors.muted, fontSize: 11 }}>
              上次同步：{formatTime(status()?.lastSync ?? "")}
            </Text>
          </View>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button testID="sync-now" disabled={busy()} onPress={() => void syncNow()} style={primaryButtonStyle}>
              <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>{busy() ? "同步中…" : "立即同步"}</Text>
            </Button>
            <Button testID="sync-reset" disabled={busy()} onPress={() => void resetLocal()} style={dangerButtonStyle}>
              <Text style={{ color: colors.danger, fontSize: 12 }}>{resetArmed() ? "再次点击确认断开" : "断开本地同步配置"}</Text>
            </Button>
            <View style={{ flex: 1 }} />
            <Button testID="sync-close" onPress={props.onClose} style={secondaryButtonStyle}>
              <Text style={{ color: colors.text, fontSize: 12 }}>关闭</Text>
            </Button>
          </View>
        </If>

        <If when={!loading() && !status()?.configured}>
          <View style={{ flexDirection: "row", gap: 6, marginBottom: 12 }}>
            <Button
              testID="sync-mode-create"
              onPress={() => mode.set("create")}
              style={{ ...secondaryButtonStyle, height: 28, borderColor: mode() === "create" ? colors.accent : colors.border }}
            >
              <Text style={{ color: mode() === "create" ? colors.accent : colors.text, fontSize: 11 }}>创建新保险库</Text>
            </Button>
            <Button
              testID="sync-mode-join"
              onPress={() => mode.set("join")}
              style={{ ...secondaryButtonStyle, height: 28, borderColor: mode() === "join" ? colors.accent : colors.border }}
            >
              <Text style={{ color: mode() === "join" ? colors.accent : colors.text, fontSize: 11 }}>加入现有保险库</Text>
            </Button>
          </View>

          <View style={{ flexDirection: "column", marginBottom: 10 }}>
            <Text style={labelStyle}>WebDAV 地址</Text>
            <Input testID="sync-url" value={url()} onChange={(e) => url.set(e.value)} placeholder="https://example.com/dav/" autoCapitalize="none" autoCorrect={false} style={{ ...inputStyle, height: 32, fontSize: 12 }} />
          </View>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <View style={{ flex: 1, flexDirection: "column", marginBottom: 10 }}>
              <Text style={labelStyle}>用户名</Text>
              <Input testID="sync-user" value={username()} onChange={(e) => username.set(e.value)} autoCapitalize="none" autoCorrect={false} style={{ ...inputStyle, height: 32, fontSize: 12 }} />
            </View>
            <View style={{ flex: 1, flexDirection: "column", marginBottom: 10 }}>
              <Text style={labelStyle}>密码 / 应用专用密码</Text>
              <Input testID="sync-password" value={password()} onChange={(e) => password.set(e.value)} masked={true} autoCapitalize="none" autoCorrect={false} style={{ ...inputStyle, height: 32, fontSize: 12 }} />
            </View>
          </View>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <View style={{ flex: 1, flexDirection: "column", marginBottom: 10 }}>
              <Text style={labelStyle}>Vault ID（{mode() === "join" ? "必填" : "可留空自动生成"}）</Text>
              <Input testID="sync-vault-id" value={vaultId()} onChange={(e) => vaultId.set(e.value)} placeholder={mode() === "join" ? "现有保险库的 Vault ID" : "留空自动生成"} autoCapitalize="none" autoCorrect={false} style={{ ...inputStyle, height: 32, fontSize: 12 }} />
            </View>
            <View style={{ flex: 1, flexDirection: "column", marginBottom: 10 }}>
              <Text style={labelStyle}>保险库主口令</Text>
              <Input testID="sync-passphrase" value={passphrase()} onChange={(e) => passphrase.set(e.value)} masked={true} autoCapitalize="none" autoCorrect={false} style={{ ...inputStyle, height: 32, fontSize: 12 }} />
            </View>
          </View>
          <Text style={{ color: colors.faint, fontSize: 11, marginBottom: 12 }}>
            主口令不会上传，忘记后无法找回；新设备加入需要 Vault ID 与同一主口令。口令解锁后 VaultKey 使用本机密钥缓存。
          </Text>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button testID="sync-init" disabled={busy()} onPress={() => void setup()} style={primaryButtonStyle}>
              <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>{busy() ? "处理中…" : "初始化并同步"}</Text>
            </Button>
            <View style={{ flex: 1 }} />
            <Button testID="sync-close" onPress={props.onClose} style={secondaryButtonStyle}>
              <Text style={{ color: colors.text, fontSize: 12 }}>关闭</Text>
            </Button>
          </View>
        </If>
      </View>
    </Dialog>
  );
}
