import { signal, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import { errorText } from "./model";
import { colors, inputStyle, labelStyle, primaryButtonStyle, secondaryButtonStyle } from "./theme";

function Field(props: { label: string; children: any; hint?: string }) {
  return (
    <View style={{ flexDirection: "column", marginBottom: 12 }}>
      <Text style={labelStyle}>{props.label}</Text>
      {props.children}
      <If when={props.hint}>
        <Text style={{ color: colors.faint, fontSize: 11, marginTop: 4 }}>{props.hint}</Text>
      </If>
    </View>
  );
}

export function WebDavDialog(props: { onClose: () => void }) {
  const url = signal("");
  const username = signal("");
  const password = signal("");
  const busy = signal(false);
  const error = signal("");
  const result = signal<null | { move: boolean; cleanup: boolean; url: string }>(null);

  const run = async () => {
    if (busy()) return;
    busy.set(true);
    error.set("");
    result.set(null);
    try {
      const raw = await Ferry.webdavProbe(url().trim(), username(), password());
      const parsed = JSON.parse(raw) as { move: boolean; cleanup: boolean; url: string };
      result.set(parsed);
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
        width: 520,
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
        <Text style={{ color: colors.text, fontSize: 17, fontWeight: "bold", marginBottom: 4 }}>
          WebDAV 兼容性测试
        </Text>
        <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 16 }}>
          验证 PROPFIND、MKCOL、PUT、GET、MOVE、DELETE 与 Basic 认证。测试会创建一个随机的
          ferry-probe 目录并在结束后删除；目前仅做连通性验证，不同步业务数据。
        </Text>

        <Field label="WebDAV 地址" hint="例如 Nextcloud：https://cloud.example.com/remote.php/dav/files/你的用户名/；仅 localhost 允许 HTTP。">
          <Input
            testID="webdav-url"
            value={url()}
            onChange={(e) => url.set(e.value)}
            placeholder="https://example.com/dav/"
            autoCapitalize="none"
            autoCorrect={false}
            style={inputStyle}
          />
        </Field>
        <Field label="用户名">
          <Input
            testID="webdav-user"
            value={username()}
            onChange={(e) => username.set(e.value)}
            placeholder="WebDAV 用户名"
            autoCapitalize="none"
            autoCorrect={false}
            style={inputStyle}
          />
        </Field>
        <Field label="密码 / 应用专用密码">
          <Input
            testID="webdav-password"
            value={password()}
            onChange={(e) => password.set(e.value)}
            placeholder="应用专用密码"
            masked={true}
            autoCapitalize="none"
            autoCorrect={false}
            style={inputStyle}
          />
        </Field>

        <If when={error()}>
          <Text
            testID="webdav-error"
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

        <If when={result()}>
          {(r) => (
            <View
              testID="webdav-result"
              style={{
                backgroundColor: "#13231a",
                borderWidth: 1,
                borderColor: "#2c5a3d",
                borderRadius: 8,
                padding: 10,
                marginBottom: 10,
              }}
            >
              <Text style={{ color: colors.green, fontSize: 12, fontWeight: "bold", marginBottom: 4 }}>
                ✓ WebDAV 基础操作通过
              </Text>
              <Text style={{ color: colors.muted, fontSize: 11 }}>
                PROPFIND / MKCOL / PUT / GET / DELETE 正常；MOVE：{r().move ? "支持" : "未确认（将使用回退方案）"}；清理：
                {r().cleanup ? "完成" : "未完成，请检查测试目录"}
              </Text>
              <Text style={{ color: colors.faint, fontSize: 10, marginTop: 4, numberOfLines: 1 }}>
                {r().url}
              </Text>
            </View>
          )}
        </If>

        <View style={{ flexDirection: "row", gap: 8, marginTop: 4, justifyContent: "flex-end" }}>
          <Button testID="webdav-close" onPress={props.onClose} style={secondaryButtonStyle}>
            <Text style={{ color: colors.text, fontSize: 12 }}>关闭</Text>
          </Button>
          <Button testID="webdav-test" disabled={busy()} onPress={run} style={primaryButtonStyle}>
            <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>
              {busy() ? "测试中…" : "开始测试"}
            </Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
