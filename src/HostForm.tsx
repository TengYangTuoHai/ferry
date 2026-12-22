import { signal, Text, View } from "nsh";
import { Scroll } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import type { Host } from "./model";
import { errorText } from "./model";
import { colors, dangerButtonStyle, inputStyle, labelStyle, primaryButtonStyle, secondaryButtonStyle } from "./theme";

function Field(props: { label: string; testID?: string; children: any; hint?: string }) {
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

export function HostForm(props: {
  initial: Host | null;
  hosts: Host[];
  defaultGroup?: string;
  onClose: () => void;
  onSaved: () => void;
}) {
  const editing = props.initial;
  const name = signal(editing?.name ?? "");
  const host = signal(editing?.host ?? "");
  const protocol = signal<"ssh" | "ftp" | "ftps" | "ftpsi">(
    editing?.protocol === "ftp"
      ? "ftp"
      : editing?.protocol === "ftps"
        ? "ftps"
        : editing?.protocol === "ftpsi"
          ? "ftpsi"
          : "ssh",
  );
  const port = signal(String(editing?.port ?? 22));
  const username = signal(editing?.username ?? "");
  const authMethod = signal<"password" | "key" | "agent">(
    editing?.authMethod === "key" ? "key" : editing?.authMethod === "agent" ? "agent" : "password",
  );
  const password = signal("");
  const keyPath = signal(editing?.keyPath ?? "");
  const passphrase = signal("");
  const jumpIds = signal<string[]>(editing?.jumpIds ?? []);
  const group = signal(editing?.group ?? props.defaultGroup ?? "");
  const tags = signal((editing?.tags ?? []).join(", "));
  const favorite = signal(editing?.favorite ?? false);
  const error = signal("");
  const busy = signal(false);
  const deleteArmed = signal(false);

  const save = async () => {
    if (busy()) return;
    error.set("");
    if (!host().trim()) {
      error.set("请填写主机地址");
      return;
    }
    if (!username().trim()) {
      error.set("请填写用户名");
      return;
    }
    if (!/^\d+$/.test(port().trim())) {
      error.set("端口必须是 1–65535 之间的整数");
      return;
    }
    const portNum = Number.parseInt(port(), 10);
    if (!Number.isFinite(portNum) || portNum < 1 || portNum > 65535) {
      error.set("端口必须在 1–65535 之间");
      return;
    }
    if (protocol() === "ssh" && authMethod() === "key" && !keyPath().trim()) {
      error.set("请填写私钥文件路径");
      return;
    }
    const needsPassword = protocol() !== "ssh" || authMethod() === "password";
    if (needsPassword && !password() && !editing?.hasPassword) {
      error.set("请填写密码（该主机尚未保存密码）");
      return;
    }
    const byId = new Map(props.hosts.map((h) => [h.id, h]));
    const validJumps = protocol() === "ssh"
      ? jumpIds().filter((id) => {
          const jump = byId.get(id);
          return jump && jump.id !== editing?.id && jump.protocol === "ssh";
        })
      : [];
    if (protocol() === "ssh" && editing?.id) {
      // Walk the selected chain to reject A → B → A cycles before saving.
      const seen = new Set<string>();
      const stack = [...validJumps];
      while (stack.length > 0) {
        const id = stack.pop() as string;
        if (id === editing.id) {
          error.set("跳板机链不能形成循环");
          return;
        }
        if (seen.has(id)) continue;
        seen.add(id);
        for (const next of byId.get(id)?.jumpIds ?? []) stack.push(next);
      }
    }
    busy.set(true);
    try {
      const payload: Record<string, unknown> = {
        name: name().trim(),
        host: host().trim(),
        port: portNum,
        username: username().trim(),
        protocol: protocol(),
        authMethod: protocol() === "ftp" || protocol() === "ftps" || protocol() === "ftpsi" ? "password" : authMethod(),
        group: group().trim(),
        tags: tags()
          .split(",")
          .map((tag) => tag.trim())
          .filter((tag) => tag.length > 0),
        favorite: favorite(),
      };
      if (editing?.id) payload.id = editing.id;
      if (password()) payload.password = password();
      if (protocol() === "ssh" && authMethod() === "key") {
        payload.keyPath = keyPath().trim();
        if (passphrase()) payload.passphrase = passphrase();
      }
      payload.jumpIds = validJumps;
      await Ferry.saveHost(JSON.stringify(payload));
      props.onSaved();
    } catch (e) {
      error.set(errorText(e));
    } finally {
      busy.set(false);
    }
  };

  const remove = async () => {
    if (!editing) return;
    if (!deleteArmed()) {
      deleteArmed.set(true);
      return;
    }
    if (busy()) return;
    busy.set(true);
    error.set("");
    try {
      await Ferry.deleteHost(editing.id);
      props.onSaved();
    } catch (e) {
      error.set(errorText(e));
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
        width: 460,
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
          {editing ? "编辑主机" : "新建主机"}
        </Text>
        <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 16 }}>
          凭据保存在本机加密存储中；密码不会显示在主机列表中。
        </Text>

        <Scroll style={{ maxHeight: 540, flexShrink: 1 }}>
        <View style={{ flexDirection: "column", marginBottom: 12 }}>
          <Text style={labelStyle}>协议</Text>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button
              testID="proto-ssh"
              onPress={() => {
                const wasFtp = protocol() !== "ssh";
                protocol.set("ssh");
                if (wasFtp && port() === "21") port.set("22");
              }}
              style={
                protocol() === "ssh"
                  ? { ...secondaryButtonStyle, borderColor: colors.accent }
                  : secondaryButtonStyle
              }
            >
              <Text style={{ color: protocol() === "ssh" ? colors.accent : colors.text, fontSize: 12 }}>SSH</Text>
            </Button>
            <Button
              testID="proto-ftp"
              onPress={() => {
                protocol.set("ftp");
                authMethod.set("password");
                if (port() === "22") port.set("21");
              }}
              style={
                protocol() === "ftp"
                  ? { ...secondaryButtonStyle, borderColor: colors.accent }
                  : secondaryButtonStyle
              }
            >
              <Text style={{ color: protocol() === "ftp" ? colors.accent : colors.text, fontSize: 12 }}>FTP</Text>
            </Button>
            <Button
              testID="proto-ftps"
              onPress={() => {
                protocol.set("ftps");
                authMethod.set("password");
                if (port() === "22" || port() === "990") port.set("21");
              }}
              style={
                protocol() === "ftps"
                  ? { ...secondaryButtonStyle, borderColor: colors.accent }
                  : secondaryButtonStyle
              }
            >
              <Text style={{ color: protocol() === "ftps" ? colors.accent : colors.text, fontSize: 12 }}>
                FTPS（显式 TLS）
              </Text>
            </Button>
            <Button
              testID="proto-ftpsi"
              onPress={() => {
                protocol.set("ftpsi");
                authMethod.set("password");
                if (port() === "22" || port() === "21") port.set("990");
              }}
              style={
                protocol() === "ftpsi"
                  ? { ...secondaryButtonStyle, borderColor: colors.accent }
                  : secondaryButtonStyle
              }
            >
              <Text style={{ color: protocol() === "ftpsi" ? colors.accent : colors.text, fontSize: 12 }}>
                FTPS（隐式）
              </Text>
            </Button>
          </View>
        </View>

        <Field label="名称">
          <Input
            testID="host-name"
            value={name()}
            onChange={(e) => name.set(e.value)}
            placeholder="例如：生产 Web"
            style={inputStyle}
          />
        </Field>

        <View style={{ flexDirection: "row", gap: 10 }}>
          <View style={{ flex: 1, flexDirection: "column" }}>
            <Field label="主机地址">
              <Input
                testID="host-address"
                value={host()}
                onChange={(e) => host.set(e.value)}
                placeholder="IP 或域名"
                autoCapitalize="none"
                autoCorrect={false}
                style={inputStyle}
              />
            </Field>
          </View>
          <View style={{ width: 100, flexDirection: "column" }}>
            <Field label="端口">
              <Input
                testID="host-port"
                value={port()}
                onChange={(e) => port.set(e.value)}
                placeholder="22"
                style={inputStyle}
              />
            </Field>
          </View>
        </View>

        <Field label="用户名">
          <Input
            testID="host-username"
            value={username()}
            onChange={(e) => username.set(e.value)}
            placeholder="root"
            autoCapitalize="none"
            autoCorrect={false}
            style={inputStyle}
          />
        </Field>

        <View style={{ flexDirection: "row", gap: 10 }}>
          <View style={{ flex: 1, flexDirection: "column" }}>
            <Field label="分组（可选）">
              <Input
                testID="host-group"
                value={group()}
                onChange={(e) => group.set(e.value)}
                placeholder="例如：生产 / 客户"
                style={inputStyle}
              />
            </Field>
          </View>
          <View style={{ flex: 1, flexDirection: "column" }}>
            <Field label="标签（逗号分隔）">
              <Input
                testID="host-tags"
                value={tags()}
                onChange={(e) => tags.set(e.value)}
                placeholder="web, prod"
                style={inputStyle}
              />
            </Field>
          </View>
        </View>

        <Button
          testID="host-favorite"
          onPress={() => favorite.set(!favorite())}
          style={{
            ...secondaryButtonStyle,
            height: 30,
            alignSelf: "flex-start",
            marginBottom: 12,
            borderColor: favorite() ? colors.amber : colors.border,
          }}
        >
          <Text style={{ color: favorite() ? colors.amber : colors.muted, fontSize: 11 }}>
            {favorite() ? "★ 已收藏" : "☆ 加入收藏"}
          </Text>
        </Button>

        <If when={protocol() === "ssh"}>
        <View style={{ flexDirection: "column", marginBottom: 12 }}>
          <Text style={labelStyle}>认证方式</Text>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button
              testID="auth-password"
              onPress={() => authMethod.set("password")}
              style={
                authMethod() === "password"
                  ? { ...secondaryButtonStyle, borderColor: colors.accent, color: colors.accent }
                  : secondaryButtonStyle
              }
            >
              <Text style={{ color: authMethod() === "password" ? colors.accent : colors.text, fontSize: 12 }}>
                密码
              </Text>
            </Button>
            <Button
              testID="auth-key"
              onPress={() => authMethod.set("key")}
              style={
                authMethod() === "key"
                  ? { ...secondaryButtonStyle, borderColor: colors.accent, color: colors.accent }
                  : secondaryButtonStyle
              }
            >
              <Text style={{ color: authMethod() === "key" ? colors.accent : colors.text, fontSize: 12 }}>
                私钥
              </Text>
            </Button>
            <Button
              testID="auth-agent"
              onPress={() => authMethod.set("agent")}
              style={
                authMethod() === "agent"
                  ? { ...secondaryButtonStyle, borderColor: colors.accent, color: colors.accent }
                  : secondaryButtonStyle
              }
            >
              <Text style={{ color: authMethod() === "agent" ? colors.accent : colors.text, fontSize: 12 }}>
                SSH Agent
              </Text>
            </Button>
          </View>
        </View>
        </If>

        <If when={protocol() !== "ssh" || authMethod() === "password"}>
          <Field label="密码" hint={editing?.hasPassword ? "留空则保留已保存的密码" : "密码会加密保存在本机"}>
            <Input
              testID="host-password"
              value={password()}
              onChange={(e) => password.set(e.value)}
              placeholder={editing?.hasPassword ? "••••••••" : "SSH 密码"}
              masked={true}
              autoCapitalize="none"
              autoCorrect={false}
              style={inputStyle}
            />
          </Field>
        </If>

        <If when={protocol() === "ssh" && authMethod() === "key"}>
          <Field label="私钥文件">
            <Input
              testID="host-keypath"
              value={keyPath()}
              onChange={(e) => keyPath.set(e.value)}
              placeholder="~/.ssh/id_ed25519"
              autoCapitalize="none"
              autoCorrect={false}
              style={inputStyle}
            />
          </Field>
          <Field label="私钥口令（可选）">
            <Input
              testID="host-passphrase"
              value={passphrase()}
              onChange={(e) => passphrase.set(e.value)}
              placeholder="没有口令可留空"
              masked={true}
              autoCapitalize="none"
              autoCorrect={false}
              style={inputStyle}
            />
          </Field>
        </If>

        <If when={protocol() === "ssh" && props.hosts.filter((h) => h.id !== editing?.id).length > 0}>
          <View style={{ flexDirection: "column", marginBottom: 12 }}>
            <Text style={labelStyle}>跳板机（可选，按点击顺序依次连接）</Text>
            <View style={{ flexDirection: "column", gap: 4 }}>
              <Each of={props.hosts.filter((h) => h.id !== editing?.id)} key={(h) => h.id}>
                {(item) => {
                  const h = item();
                  const index = () => jumpIds().indexOf(h.id);
                  const isSsh = h.protocol === "ssh";
                  return (
                    <Button
                      testID={`jump-${h.id}`}
                      onPress={() => {
                        if (index() >= 0) {
                          jumpIds.set(jumpIds().filter((id) => id !== h.id));
                        } else if (isSsh) {
                          jumpIds.set([...jumpIds(), h.id]);
                        }
                      }}
                      style={{
                        ...secondaryButtonStyle,
                        height: 30,
                        justifyContent: "flex-start",
                        opacity: isSsh || index() >= 0 ? 1 : 0.55,
                        borderColor: index() >= 0 ? colors.accent : colors.border,
                      }}
                    >
                      <Text style={{ color: index() >= 0 ? colors.accent : colors.text, fontSize: 12 }}>
                        {index() >= 0 ? `${index() + 1}. ` : ""}
                        {h.name}（{h.username}@{h.host}:{h.port}）
                        {!isSsh && index() < 0 ? " · 仅 SSH 主机可作跳板" : ""}
                      </Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
            <Text style={{ color: colors.faint, fontSize: 11, marginTop: 4 }}>
              再次点击已选主机可取消；连接时会按顺序逐跳建立隧道。
            </Text>
          </View>
        </If>
        </Scroll>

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

        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, marginTop: 6 }}>
          <Button testID="host-save" disabled={busy()} onPress={save} style={primaryButtonStyle}>
            <Text style={{ color: "#fff", fontSize: 13, fontWeight: "bold" }}>
              {busy() ? "保存中…" : editing ? "保存修改" : "添加主机"}
            </Text>
          </Button>
          <Button testID="host-cancel" onPress={props.onClose} style={secondaryButtonStyle}>
            <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
          </Button>
          <View style={{ flex: 1 }} />
          <If when={editing}>
            <Button testID="host-delete" disabled={busy()} onPress={remove} style={dangerButtonStyle}>
              <Text style={{ color: colors.danger, fontSize: 12 }}>
                {deleteArmed() ? "再次点击确认删除" : "删除主机"}
              </Text>
            </Button>
          </If>
        </View>
      </View>
    </Dialog>
  );
}
