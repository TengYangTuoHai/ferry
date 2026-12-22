import { Clipboard, signal, Text, View } from "nsh";
import { pickSavePath } from "nsh/desktop";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import { errorText } from "./model";
import { colors, inputStyle, monoFont, primaryButtonStyle, secondaryButtonStyle } from "./theme";

interface ExportResult {
  path: string;
  recoveryKey: string;
  hosts: number;
  forwards: number;
  knownHosts: number;
}

interface ImportResult {
  hosts: number;
  forwards: number;
  knownHosts: number;
  skipped: number;
  warnings: string[];
}

export function VaultDialog(props: { onClose: () => void; onImported: () => void }) {
  const tab = signal<"export" | "import">("export");
  const passphrase = signal("");
  const confirm = signal("");
  const exporting = signal(false);
  const exportResult = signal<ExportResult | null>(null);
  const copied = signal(false);

  const importPath = signal("");
  const secret = signal("");
  const overwrite = signal(false);
  const importing = signal(false);
  const importResult = signal<ImportResult | null>(null);
  const error = signal("");

  const doExport = async () => {
    if (exporting()) return;
    error.set("");
    exportResult.set(null);
    const pass = passphrase();
    if (pass.trim().length < 8) {
      error.set("主口令至少 8 个字符");
      return;
    }
    if (pass !== confirm()) {
      error.set("两次输入的主口令不一致");
      return;
    }
    exporting.set(true);
    try {
      let path = "";
      try {
        const chosen = await pickSavePath({
          fileName: `ferry-${new Date().toISOString().slice(0, 10)}.ferryvault`,
          title: "导出 Ferry 保险库",
          buttonLabel: "导出",
          filters: [{ name: "Ferry Vault", extensions: ["ferryvault"] }],
        });
        if (!chosen) return;
        path = chosen;
      } catch {
        path = await Ferry.defaultDownloadPath(
          `ferry-${new Date().toISOString().slice(0, 10)}.ferryvault`,
        );
      }
      const raw = await Ferry.vaultExport(
        JSON.stringify({ path, passphrase: pass }),
      );
      exportResult.set(JSON.parse(raw) as ExportResult);
    } catch (e) {
      error.set(errorText(e));
    } finally {
      exporting.set(false);
    }
  };

  const copyRecovery = async () => {
    const key = exportResult()?.recoveryKey;
    if (!key) return;
    try {
      await Clipboard.writeText(key);
      copied.set(true);
      setTimeout(() => copied.set(false), 2000);
    } catch (e) {
      error.set(errorText(e));
    }
  };

  const chooseFile = async () => {
    error.set("");
    try {
      const path = await Ferry.pickVaultFile();
      if (path) importPath.set(path);
    } catch (e) {
      error.set(errorText(e));
    }
  };

  const doImport = async () => {
    if (importing()) return;
    error.set("");
    importResult.set(null);
    if (!importPath().trim()) {
      error.set("请选择或填写保险库文件路径");
      return;
    }
    if (!secret().trim()) {
      error.set("请输入主口令或恢复密钥");
      return;
    }
    importing.set(true);
    try {
      const raw = await Ferry.vaultImport(
        JSON.stringify({
          path: importPath().trim(),
          secret: secret().trim(),
          overwrite: overwrite(),
        }),
      );
      importResult.set(JSON.parse(raw) as ImportResult);
      props.onImported();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      importing.set(false);
    }
  };

  return (
    <Dialog
      open={true}
      onOpenChange={(e) => {
        if (!e.open) props.onClose();
      }}
      style={{
        width: 580,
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
        <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 12 }}>
          <Text style={{ color: colors.text, fontSize: 17, fontWeight: "bold", flex: 1 }}>
            加密保险库
          </Text>
          <View style={{ flexDirection: "row", gap: 6 }}>
            <Button
              testID="vault-tab-export"
              onPress={() => {
                tab.set("export");
                error.set("");
              }}
              style={{
                ...secondaryButtonStyle,
                height: 28,
                borderColor: tab() === "export" ? colors.accent : colors.border,
              }}
            >
              <Text style={{ color: tab() === "export" ? colors.accent : colors.muted, fontSize: 11 }}>
                导出
              </Text>
            </Button>
            <Button
              testID="vault-tab-import"
              onPress={() => {
                tab.set("import");
                error.set("");
              }}
              style={{
                ...secondaryButtonStyle,
                height: 28,
                borderColor: tab() === "import" ? colors.accent : colors.border,
              }}
            >
              <Text style={{ color: tab() === "import" ? colors.accent : colors.muted, fontSize: 11 }}>
                导入
              </Text>
            </Button>
          </View>
        </View>

        <If when={tab() === "export"}>
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 12 }}>
              导出主机、凭据、分组 / 标签 / 收藏、端口转发和 known_hosts。文件用主口令加密，
              同时生成一个只显示一次的恢复密钥。
            </Text>
            <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 4 }}>主口令（至少 8 位）</Text>
            <Input
              testID="vault-passphrase"
              value={passphrase()}
              onChange={(e) => passphrase.set(e.value)}
              placeholder="用于加密保险库"
              masked={true}
              style={{ ...inputStyle, marginBottom: 10 }}
            />
            <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 4 }}>确认主口令</Text>
            <Input
              testID="vault-passphrase-confirm"
              value={confirm()}
              onChange={(e) => confirm.set(e.value)}
              placeholder="再次输入"
              masked={true}
              onSubmit={doExport}
              style={{ ...inputStyle, marginBottom: 12 }}
            />
            <Button
              testID="vault-export"
              onPress={() => void doExport()}
              style={primaryButtonStyle}
            >
              <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>
                {exporting() ? "导出中…" : "选择位置并导出"}
              </Text>
            </Button>

            <If when={exportResult()}>
              <View
                testID="vault-export-result"
                style={{
                  marginTop: 12,
                  padding: 10,
                  borderRadius: 8,
                  backgroundColor: colors.bg,
                  borderWidth: 1,
                  borderColor: colors.borderSoft,
                  flexDirection: "column",
                }}
              >
                <Text style={{ color: colors.green, fontSize: 12, fontWeight: "bold" }}>
                  已导出 {exportResult()?.hosts ?? 0} 台主机、{exportResult()?.forwards ?? 0} 个转发、
                  {exportResult()?.knownHosts ?? 0} 条 known_hosts
                </Text>
                <Text style={{ color: colors.muted, fontSize: 10, fontFamily: monoFont, marginTop: 4 }}>
                  {exportResult()?.path}
                </Text>
                <Text style={{ color: colors.amber, fontSize: 11, marginTop: 10 }}>
                  恢复密钥（只显示一次，请离线保存）：
                </Text>
                <View style={{ flexDirection: "row", alignItems: "center", marginTop: 4 }}>
                  <Text
                    testID="vault-recovery-key"
                    style={{ flex: 1, color: colors.text, fontSize: 12, fontFamily: monoFont }}
                  >
                    {exportResult()?.recoveryKey}
                  </Text>
                  <Button
                    testID="vault-copy-recovery"
                    onPress={() => void copyRecovery()}
                    style={{ ...secondaryButtonStyle, height: 26, marginLeft: 8 }}
                  >
                    <Text style={{ color: colors.accent, fontSize: 10 }}>{copied() ? "已复制" : "复制"}</Text>
                  </Button>
                </View>
              </View>
            </If>
          </View>
        </If>

        <If when={tab() === "import"}>
          <View style={{ flexDirection: "column" }}>
            <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 12 }}>
              使用主口令或恢复密钥解密 `.ferryvault` 文件。默认合并并保留已有主机；
              开启“覆盖同 ID 记录”会更新已存在的记录。
            </Text>
            <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 4 }}>保险库文件</Text>
            <View style={{ flexDirection: "row", gap: 6, marginBottom: 10 }}>
              <View style={{ flex: 1 }}>
                <Input
                  testID="vault-import-path"
                  value={importPath()}
                  onChange={(e) => importPath.set(e.value)}
                  placeholder="/path/to/ferry.ferryvault"
                  style={{ ...inputStyle, fontSize: 12 }}
                />
              </View>
              <Button
                testID="vault-choose-file"
                onPress={() => void chooseFile()}
                style={{ ...secondaryButtonStyle, height: 36 }}
              >
                <Text style={{ color: colors.text, fontSize: 11 }}>选择…</Text>
              </Button>
            </View>
            <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 4 }}>主口令或恢复密钥</Text>
            <Input
              testID="vault-import-secret"
              value={secret()}
              onChange={(e) => secret.set(e.value)}
              placeholder="输入主口令或恢复密钥"
              masked={true}
              onSubmit={doImport}
              style={{ ...inputStyle, marginBottom: 10 }}
            />
            <Button
              testID="vault-overwrite"
              onPress={() => overwrite.set(!overwrite())}
              style={{
                ...secondaryButtonStyle,
                height: 28,
                alignSelf: "flex-start",
                marginBottom: 12,
                borderColor: overwrite() ? colors.amber : colors.border,
              }}
            >
              <Text style={{ color: overwrite() ? colors.amber : colors.muted, fontSize: 10 }}>
                {overwrite() ? "✓ " : ""}覆盖同 ID 记录
              </Text>
            </Button>
            <Button
              testID="vault-import"
              onPress={() => void doImport()}
              style={primaryButtonStyle}
            >
              <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>
                {importing() ? "导入中…" : "导入保险库"}
              </Text>
            </Button>

            <If when={importResult()}>
              <View
                testID="vault-import-result"
                style={{
                  marginTop: 12,
                  padding: 10,
                  borderRadius: 8,
                  backgroundColor: "#14251b",
                  borderWidth: 1,
                  borderColor: "#24402e",
                  flexDirection: "column",
                }}
              >
                <Text style={{ color: colors.green, fontSize: 12, fontWeight: "bold" }}>
                  已导入 {importResult()?.hosts ?? 0} 台主机、{importResult()?.forwards ?? 0} 个转发、
                  {importResult()?.knownHosts ?? 0} 条 known_hosts
                  {(importResult()?.skipped ?? 0) > 0 ? `，跳过 ${importResult()?.skipped} 条已有记录` : ""}
                </Text>
                <If when={(importResult()?.warnings.length ?? 0) > 0}>
                  <Text style={{ color: colors.muted, fontSize: 10, marginTop: 4 }}>
                    {importResult()?.warnings.slice(0, 2).join("；")}
                  </Text>
                </If>
              </View>
            </If>
          </View>
        </If>

        <If when={error()}>
          <Text style={{ color: colors.danger, fontSize: 11, marginTop: 10 }}>{error()}</Text>
        </If>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", marginTop: 14 }}>
          <Button onPress={props.onClose} style={secondaryButtonStyle}>
            <Text style={{ color: colors.text, fontSize: 12 }}>关闭</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
