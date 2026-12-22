import { cleanup, computed, effect, mount, platform, safeArea, signal, Text, View, Scroll, windowSize } from "nsh";
import { Button, Input } from "nsh/base";
import { Window, titleBar } from "nsh/desktop";
import { Ferry } from "ferry-native";
import type { Host } from "./src/model";
import { errorText, makeLocalHost } from "./src/model";
import { HostForm } from "./src/HostForm";
import { Workspace } from "./src/Workspace";
import { FtpWorkspace } from "./src/FtpWorkspace";
import { WebDavDialog } from "./src/WebDavDialog";
import { SyncDialog } from "./src/SyncDialog";
import { SshImportDialog } from "./src/SshImportDialog";
import { KnownHostsDialog } from "./src/KnownHostsDialog";
import { VaultDialog } from "./src/VaultDialog";
import { AuthPromptDialog } from "./src/AuthPromptDialog";
import type { AuthPromptRequest } from "./src/AuthPromptDialog";
import { TransferDock } from "./src/TransferDock";
import { colors, inputStyle, monoFont, pageStyle, primaryButtonStyle, secondaryButtonStyle } from "./src/theme";

function HostListScreen() {
  const compact = computed(() => windowSize().width < 700);
  const mobile = computed(() => platform.os === "ios" || platform.os === "android");
  const hosts = signal<Host[]>([]);
  const loading = signal(true);
  const listError = signal("");
  const query = signal("");
  const formOpen = signal(false);
  const editing = signal<Host | null>(null);
  const workspaceHost = signal<Host | null>(null);
  const webdavOpen = signal(false);
  const syncOpen = signal(false);
  const sshImportOpen = signal(false);
  const knownHostsOpen = signal(false);
  const vaultOpen = signal(false);
  const filterMode = signal<"all" | "favorite" | "recent">("all");
  const groupFilter = signal<string | null>(null);
  const tagFilter = signal<string | null>(null);

  const loadHosts = async () => {
    listError.set("");
    try {
      const raw = await Ferry.listHosts();
      const parsed = JSON.parse(raw) as Host[];
      hosts.set(parsed);
    } catch (e) {
      listError.set(errorText(e));
    } finally {
      loading.set(false);
    }
  };

  void loadHosts();

  let autoSyncing = false;
  const autoSyncTimer = setInterval(() => {
    void (async () => {
      if (autoSyncing) return;
      autoSyncing = true;
      try {
        if (!(await Ferry.syncPending())) return;
        await Ferry.syncNow();
        await loadHosts();
      } catch {
        // Auto-sync is best-effort; failures stay in the manual dialog.
      } finally {
        autoSyncing = false;
      }
    })();
  }, 6000);
  cleanup(() => clearInterval(autoSyncTimer));

  const groups = computed(() => {
    const out: string[] = [];
    for (const host of hosts()) {
      const group = host.group?.trim();
      if (group && !out.includes(group)) out.push(group);
    }
    return out.sort((a, b) => a.localeCompare(b));
  });

  const allTags = computed(() => {
    const out: string[] = [];
    for (const host of hosts()) {
      for (const tag of host.tags ?? []) {
        if (tag && !out.includes(tag)) out.push(tag);
      }
    }
    return out.sort((a, b) => a.localeCompare(b));
  });

  const filtered = computed(() => {
    const q = query().trim().toLowerCase();
    const mode = filterMode();
    const group = groupFilter();
    const tag = tagFilter();
    const list = hosts().filter((h) => {
      if (group && (h.group ?? "") !== group) return false;
      if (tag && !(h.tags ?? []).includes(tag)) return false;
      if (mode === "favorite" && !h.favorite) return false;
      if (mode === "recent" && !h.lastUsedAt) return false;
      if (!q) return true;
      return (
        h.name.toLowerCase().includes(q) ||
        h.host.toLowerCase().includes(q) ||
        h.username.toLowerCase().includes(q) ||
        (h.group ?? "").toLowerCase().includes(q) ||
        (h.tags ?? []).some((t) => t.toLowerCase().includes(q))
      );
    });
    return list.sort((a, b) => {
      if (mode === "recent") {
        return (b.lastUsedAt ?? 0) - (a.lastUsedAt ?? 0);
      }
      if (a.favorite !== b.favorite) return a.favorite ? -1 : 1;
      const recent = (b.lastUsedAt ?? 0) - (a.lastUsedAt ?? 0);
      if (recent !== 0) return recent;
      return a.name.localeCompare(b.name);
    });
  });

  const grouped = computed(() => {
    const list = filtered();
    const flat =
      filterMode() !== "all" || groupFilter() || tagFilter() || query().trim().length > 0;
    if (flat) {
      return [{ name: "", hosts: list }];
    }
    const map = new Map<string, Host[]>();
    for (const host of list) {
      const key = host.group?.trim() || "未分组";
      const bucket = map.get(key);
      if (bucket) bucket.push(host);
      else map.set(key, [host]);
    }
    return Array.from(map.entries())
      .sort(([a], [b]) => {
        if (a === "未分组") return 1;
        if (b === "未分组") return -1;
        return a.localeCompare(b);
      })
      .map(([name, hosts]) => ({ name, hosts }));
  });

  const showGroupHeaders = computed(() => groups().length > 0);

  const toggleFavorite = async (host: Host) => {
    try {
      await Ferry.setHostFavorite(host.id, !host.favorite);
      await loadHosts();
    } catch (e) {
      listError.set(errorText(e));
    }
  };

  const openHost = (host: Host) => {
    workspaceHost.set(host);
    void Ferry.touchHost(host.id)
      .then(() => {
        const seconds = Math.floor(Date.now() / 1000);
        hosts.update((list) =>
          list.map((h) => (h.id === host.id ? { ...h, lastUsedAt: seconds } : h)),
        );
      })
      .catch(() => {
        // Recent state is best-effort.
      });
  };

  const openNew = () => {
    editing.set(null);
    formOpen.set(true);
  };

  const openEdit = (host: Host) => {
    editing.set(host);
    formOpen.set(true);
  };

  const closeForm = () => {
    formOpen.set(false);
    editing.set(null);
  };

  const saved = () => {
    formOpen.set(false);
    editing.set(null);
    void loadHosts();
  };

  return (
    <If
      when={workspaceHost()}
      else={
        <View style={{ ...pageStyle, flexDirection: "column", paddingBottom: safeArea().bottom }}>
          {/* Top bar */}
          <View
            desktop={{ windowDrag: true }}
            style={{
              minHeight: 56,
              flexDirection: "row",
              flexWrap: "wrap",
              alignItems: "center",
              paddingLeft: Math.max(compact() ? 12 : 20, titleBar().left + 8),
              paddingRight: Math.max(compact() ? 12 : 20, titleBar().right + 8),
              paddingTop: safeArea().top + 8,
              paddingBottom: 8,
              gap: 8,
              backgroundColor: colors.panel,
              borderBottomWidth: 1,
              borderBottomColor: colors.border,
            }}
          >
            <View style={{ width: 14, height: 14, borderRadius: 7, backgroundColor: colors.accent, marginRight: 8 }} />
            <Text style={{ color: colors.text, fontSize: 17, fontWeight: "bold" }}>Ferry</Text>
            <Text style={{ color: colors.muted, fontSize: 12, marginLeft: 10 }}>SSH 与文件传输工作台</Text>
            <View style={{ flex: 1, minWidth: compact() ? 0 : 12 }} />
            <Button
              testID="open-ssh-import"
              onPress={() => sshImportOpen.set(true)}
              style={{ ...secondaryButtonStyle, marginRight: 8 }}
            >
              <Text style={{ color: colors.text, fontSize: 12 }}>导入 SSH</Text>
            </Button>
            <Button
              testID="open-known-hosts"
              onPress={() => knownHostsOpen.set(true)}
              style={{ ...secondaryButtonStyle, marginRight: 8 }}
            >
              <Text style={{ color: colors.text, fontSize: 12 }}>主机指纹</Text>
            </Button>
            <Button
              testID="open-vault"
              onPress={() => vaultOpen.set(true)}
              style={{ ...secondaryButtonStyle, marginRight: 8 }}
            >
              <Text style={{ color: colors.text, fontSize: 12 }}>保险库</Text>
            </Button>
            <Button
              testID="open-sync"
              onPress={() => syncOpen.set(true)}
              style={{ ...secondaryButtonStyle, marginRight: 8 }}
            >
              <Text style={{ color: colors.text, fontSize: 12 }}>同步</Text>
            </Button>
            <Button
              testID="open-webdav"
              onPress={() => webdavOpen.set(true)}
              style={{ ...secondaryButtonStyle, marginRight: 8 }}
            >
              <Text style={{ color: colors.text, fontSize: 12 }}>WebDAV 测试</Text>
            </Button>
            <Button testID="new-host-top" onPress={openNew} style={primaryButtonStyle}>
              <Text style={{ color: "#fff", fontSize: 13, fontWeight: "bold" }}>+ 新建主机</Text>
            </Button>
          </View>

          {/* Body */}
          <View
            style={{
              flex: 1,
              alignItems: "center",
              paddingTop: compact() ? 16 : 28,
              paddingLeft: compact() ? 12 : 24,
              paddingRight: compact() ? 12 : 24,
              paddingBottom: safeArea().bottom + 8,
            }}
          >
            <View style={{ width: "100%", maxWidth: 900, flex: 1, flexDirection: "column" }}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", marginBottom: 14, gap: 8 }}>
                <View style={{ flex: 1, minWidth: compact() ? "100%" : 240 }}>
                  <Text style={{ color: colors.text, fontSize: 20, fontWeight: "bold" }}>主机</Text>
                  <Text style={{ color: colors.muted, fontSize: 12, marginTop: 3 }}>
                    选择一台主机打开终端；文件侧边栏会跟随终端当前目录。
                  </Text>
                </View>
                <View style={{ width: compact() ? "100%" : 280 }}>
                  <Input
                    testID="host-search"
                    value={query()}
                    onChange={(e) => query.set(e.value)}
                    placeholder="搜索名称、地址或用户名"
                    autoCapitalize="none"
                    autoCorrect={false}
                    style={inputStyle}
                  />
                </View>
              </View>

              <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6, marginBottom: 12 }}>
                <Button
                  testID="filter-all"
                  onPress={() => {
                    filterMode.set("all");
                    groupFilter.set(null);
                    tagFilter.set(null);
                  }}
                  style={{
                    ...secondaryButtonStyle,
                    height: 26,
                    paddingLeft: 10,
                    paddingRight: 10,
                    borderColor: filterMode() === "all" ? colors.accent : colors.border,
                  }}
                >
                  <Text style={{ color: filterMode() === "all" ? colors.accent : colors.muted, fontSize: 10 }}>全部</Text>
                </Button>
                <Button
                  testID="filter-favorite"
                  onPress={() => filterMode.set("favorite")}
                  style={{
                    ...secondaryButtonStyle,
                    height: 26,
                    paddingLeft: 10,
                    paddingRight: 10,
                    borderColor: filterMode() === "favorite" ? colors.amber : colors.border,
                  }}
                >
                  <Text style={{ color: filterMode() === "favorite" ? colors.amber : colors.muted, fontSize: 10 }}>★ 收藏</Text>
                </Button>
                <Button
                  testID="filter-recent"
                  onPress={() => filterMode.set("recent")}
                  style={{
                    ...secondaryButtonStyle,
                    height: 26,
                    paddingLeft: 10,
                    paddingRight: 10,
                    borderColor: filterMode() === "recent" ? colors.accent : colors.border,
                  }}
                >
                  <Text style={{ color: filterMode() === "recent" ? colors.accent : colors.muted, fontSize: 10 }}>最近</Text>
                </Button>
                <If when={groups().length > 0}>
                  <Text style={{ color: colors.faint, fontSize: 10, marginLeft: 6 }}>分组</Text>
                  <Each of={groups()} key={(g) => `${g}:${groupFilter() === g}`}>
                    {(item) => {
                      const g = item();
                      return (
                        <Button
                          testID={`group-filter-${g}`}
                          onPress={() => groupFilter.set(groupFilter() === g ? null : g)}
                          style={{
                            ...secondaryButtonStyle,
                            height: 26,
                            paddingLeft: 8,
                            paddingRight: 8,
                            borderColor: groupFilter() === g ? colors.accent : colors.border,
                          }}
                        >
                          <Text style={{ color: groupFilter() === g ? colors.accent : colors.muted, fontSize: 10 }}>#{g}</Text>
                        </Button>
                      );
                    }}
                  </Each>
                </If>
                <If when={allTags().length > 0}>
                  <Text style={{ color: colors.faint, fontSize: 10, marginLeft: 6 }}>标签</Text>
                  <Each of={allTags()} key={(t) => `${t}:${tagFilter() === t}`}>
                    {(item) => {
                      const t = item();
                      return (
                        <Button
                          testID={`tag-filter-${t}`}
                          onPress={() => tagFilter.set(tagFilter() === t ? null : t)}
                          style={{
                            ...secondaryButtonStyle,
                            height: 26,
                            paddingLeft: 8,
                            paddingRight: 8,
                            borderColor: tagFilter() === t ? colors.green : colors.border,
                          }}
                        >
                          <Text style={{ color: tagFilter() === t ? colors.green : colors.muted, fontSize: 10 }}>#{t}</Text>
                        </Button>
                      );
                    }}
                  </Each>
                </If>
              </View>

              <If when={listError()}>
                <View
                  style={{
                    backgroundColor: "#2a1519",
                    borderWidth: 1,
                    borderColor: "#54313a",
                    borderRadius: 8,
                    padding: 10,
                    marginBottom: 12,
                    flexDirection: "row",
                    alignItems: "center",
                  }}
                >
                  <Text style={{ color: colors.danger, fontSize: 12, flex: 1 }}>{listError()}</Text>
                  <Button onPress={() => void loadHosts()} style={{ ...secondaryButtonStyle, height: 26 }}>
                    <Text style={{ color: colors.text, fontSize: 11 }}>重试</Text>
                  </Button>
                </View>
              </If>

              <View
                style={{
                  flex: 1,
                  backgroundColor: colors.panel,
                  borderWidth: 1,
                  borderColor: colors.border,
                  borderRadius: 12,
                  overflow: "hidden",
                }}
              >
                {/* Built-in local terminal (desktop only) */}
                <If when={!mobile()}>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    paddingLeft: 16,
                    paddingRight: 16,
                    paddingTop: 12,
                    paddingBottom: 12,
                    backgroundColor: "#111a26",
                    borderBottomWidth: 1,
                    borderBottomColor: colors.borderSoft,
                  }}
                >
                  <View
                    style={{
                      width: 34,
                      height: 34,
                      borderRadius: 8,
                      backgroundColor: colors.panelAlt,
                      alignItems: "center",
                      justifyContent: "center",
                      marginRight: 12,
                    }}
                  >
                    <Text style={{ color: colors.green, fontSize: 11, fontFamily: monoFont }}>LOCAL</Text>
                  </View>
                  <View style={{ flex: 1, flexDirection: "column" }}>
                    <Text style={{ color: colors.text, fontSize: 14, fontWeight: "bold" }}>本机终端</Text>
                    <Text style={{ color: colors.muted, fontSize: 12, marginTop: 2 }}>
                      本机 shell（PTY）· 本机文件侧边栏 · 无需网络
                    </Text>
                  </View>
                  <Button testID="open-local" onPress={() => workspaceHost.set(makeLocalHost())} style={primaryButtonStyle}>
                    <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>打开本机终端</Text>
                  </Button>
                </View>
                </If>

                <Scroll style={{ flex: 1 }}>
                  <If when={loading()}>
                    <Text style={{ color: colors.muted, fontSize: 13, padding: 24 }}>正在加载主机…</Text>
                  </If>

                  <If when={!loading() && hosts().length === 0}>
                    <View style={{ alignItems: "center", paddingTop: 56, paddingBottom: 56, paddingLeft: 24, paddingRight: 24 }}>
                      <Text style={{ color: colors.text, fontSize: 16, fontWeight: "bold", marginBottom: 6 }}>
                        还没有主机
                      </Text>
                      <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 18, textAlign: "center" }}>
                        添加一台 SSH 主机，使用密码或私钥登录。连接后会打开终端，右侧可以浏览并编辑远端文件。
                      </Text>
                      <Button testID="new-host-empty" onPress={openNew} style={primaryButtonStyle}>
                        <Text style={{ color: "#fff", fontSize: 13, fontWeight: "bold" }}>+ 添加第一台主机</Text>
                      </Button>
                    </View>
                  </If>

                  <If when={!loading() && hosts().length > 0}>
                    <View style={{ flexDirection: "column" }}>
                      <Each
                        of={grouped()}
                        key={(section) =>
                          `${section.name}:${section.hosts
                            .map((h) => `${h.id}:${h.favorite}:${h.lastUsedAt ?? 0}:${h.group}:${(h.tags ?? []).join(",")}`)
                            .join("|")}`
                        }
                      >
                        {(sectionItem) => {
                          const section = sectionItem();
                          return (
                            <View style={{ flexDirection: "column" }}>
                              <If when={showGroupHeaders() && section.name}>
                                <Text
                                  style={{
                                    paddingLeft: 16,
                                    paddingTop: 10,
                                    paddingBottom: 4,
                                    color: colors.faint,
                                    fontSize: 10,
                                    fontWeight: "bold",
                                  }}
                                >
                                  {section.name}
                                </Text>
                              </If>
                              <Each
                                of={section.hosts}
                                key={(h) => `${h.id}:${h.favorite}:${h.lastUsedAt ?? 0}:${h.name}:${h.group}:${(h.tags ?? []).join(",")}`}
                              >
                                {(item) => {
                                  const host = item();
                                  const isKey = host.authMethod === "key";
                                  const isAgent = host.authMethod === "agent";
                                  return (
                                    <View
                                      style={{
                                        flexDirection: "row",
                                        alignItems: "center",
                                        paddingLeft: 16,
                                        paddingRight: 16,
                                        paddingTop: 12,
                                        paddingBottom: 12,
                                        borderBottomWidth: 1,
                                        borderBottomColor: colors.borderSoft,
                                      }}
                                    >
                                      <View
                                        style={{
                                          width: 34,
                                          height: 34,
                                          borderRadius: 8,
                                          backgroundColor: colors.panelAlt,
                                          alignItems: "center",
                                          justifyContent: "center",
                                          marginRight: 12,
                                        }}
                                      >
                                        <Text style={{ color: colors.accent, fontSize: 10, fontFamily: monoFont }}>
                                          {host.protocol === "ftp"
                                    ? "FTP"
                                    : host.protocol === "ftps"
                                      ? "FTPS"
                                      : host.protocol === "ftpsi"
                                        ? "FTPSi"
                                        : "SSH"}
                                        </Text>
                                      </View>
                                      <View style={{ flex: 1, flexDirection: "column" }}>
                                        <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                                          <Text style={{ color: colors.text, fontSize: 14, fontWeight: "bold" }}>{host.name}</Text>
                                          <View
                                            style={{
                                              paddingLeft: 6,
                                              paddingRight: 6,
                                              paddingTop: 2,
                                              paddingBottom: 2,
                                              borderRadius: 4,
                                              backgroundColor: colors.panelAlt,
                                            }}
                                          >
                                            <Text style={{ color: colors.muted, fontSize: 10 }}>
                                              {isAgent ? "Agent" : isKey ? "私钥" : "密码"}
                                            </Text>
                                          </View>
                                          <If when={(host.jumpIds?.length ?? 0) > 0}>
                                            <View
                                              style={{
                                                paddingLeft: 6,
                                                paddingRight: 6,
                                                paddingTop: 2,
                                                paddingBottom: 2,
                                                borderRadius: 4,
                                                backgroundColor: "#24321f",
                                              }}
                                            >
                                              <Text style={{ color: colors.green, fontSize: 10 }}>
                                                跳板 {host.jumpIds?.length ?? 0}
                                              </Text>
                                            </View>
                                          </If>
                                          <If when={host.group}>
                                            <View
                                              style={{
                                                paddingLeft: 6,
                                                paddingRight: 6,
                                                paddingTop: 2,
                                                paddingBottom: 2,
                                                borderRadius: 4,
                                                backgroundColor: "#1d2a3a",
                                              }}
                                            >
                                              <Text style={{ color: colors.accent, fontSize: 10 }}>#{host.group}</Text>
                                            </View>
                                          </If>
                                        </View>
                                        <Text style={{ color: colors.muted, fontSize: 12, marginTop: 2, fontFamily: monoFont }}>
                                          {host.username}@{host.host}:{host.port}
                                          {host.tags?.length ? ` · ${host.tags.map((t) => `#${t}`).join(" ")}` : ""}
                                        </Text>
                                      </View>
                                      <Button
                                        testID={`favorite-host-${host.name}`}
                                        onPress={() => void toggleFavorite(host)}
                                        style={{
                                          ...secondaryButtonStyle,
                                          width: 32,
                                          height: 32,
                                          paddingLeft: 0,
                                          paddingRight: 0,
                                          marginRight: 6,
                                          borderColor: host.favorite ? colors.amber : colors.border,
                                        }}
                                      >
                                        <Text style={{ color: host.favorite ? colors.amber : colors.faint, fontSize: 14 }}>
                                          {host.favorite ? "★" : "☆"}
                                        </Text>
                                      </Button>
                                      <Button
                                        testID={`edit-host-${host.name}`}
                                        onPress={() => openEdit(host)}
                                        style={{ ...secondaryButtonStyle, marginRight: 8 }}
                                      >
                                        <Text style={{ color: colors.text, fontSize: 12 }}>编辑</Text>
                                      </Button>
                                      <Button
                                        testID={`connect-host-${host.name}`}
                                        onPress={() => openHost(host)}
                                        style={primaryButtonStyle}
                                      >
                                        <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>
                                          {host.protocol === "ftp" || host.protocol === "ftps" || host.protocol === "ftpsi" ? "打开文件" : "打开终端"}
                                        </Text>
                                      </Button>
                                    </View>
                                  );
                                }}
                              </Each>
                            </View>
                          );
                        }}
                      </Each>
                      <If when={filtered().length === 0}>
                        <Text style={{ color: colors.muted, fontSize: 12, padding: 20 }}>没有匹配的主机</Text>
                      </If>
                    </View>
                  </If>
                </Scroll>
              </View>

              <If when={!mobile()}>
                <View style={{ flexDirection: "row", alignItems: "center", paddingTop: 12, paddingBottom: 12 }}>
                  <Text style={{ color: colors.faint, fontSize: 11 }}>
                    Phase 0 · 主机与加密凭据保存在本机 SQLite · 首次连接采用 TOFU 记录主机指纹，指纹变化时会阻断并询问
                  </Text>
                </View>
              </If>
            </View>
          </View>

          <If when={formOpen()}>
            <HostForm
              initial={editing()}
              hosts={hosts()}
              defaultGroup={groupFilter() ?? ""}
              onClose={closeForm}
              onSaved={saved}
            />
          </If>
          <If when={webdavOpen()}>
            <WebDavDialog onClose={() => webdavOpen.set(false)} />
          </If>
          <If when={syncOpen()}>
            <SyncDialog onClose={() => syncOpen.set(false)} onSynced={() => void loadHosts()} />
          </If>
          <If when={sshImportOpen()}>
            <SshImportDialog
              onClose={() => sshImportOpen.set(false)}
              onImported={() => void loadHosts()}
            />
          </If>
          <If when={knownHostsOpen()}>
            <KnownHostsDialog onClose={() => knownHostsOpen.set(false)} />
          </If>
          <If when={vaultOpen()}>
            <VaultDialog
              onClose={() => vaultOpen.set(false)}
              onImported={() => void loadHosts()}
            />
          </If>
        </View>
      }
    >
      {(host) => (
        <View style={{ flex: 1, backgroundColor: colors.bg }}>
          <If
            when={host().protocol === "ftp" || host().protocol === "ftps" || host().protocol === "ftpsi"}
            else={<Workspace host={host()} onBack={() => workspaceHost.set(null)} />}
          >
            <FtpWorkspace host={host()} onBack={() => workspaceHost.set(null)} />
          </If>
        </View>
      )}
    </If>
  );
}

export function App() {
  const authRequests = signal<AuthPromptRequest[]>([]);
  Ferry.onAuthPrompt((raw) => {
    try {
      const req = JSON.parse(raw) as AuthPromptRequest;
      authRequests.update((list) => [...list, req]);
    } catch {
      // ignore malformed prompt payload
    }
  });
  return (
    <Window
      id="main"
      title="Ferry"
      titleBar={{ style: "hidden", height: 56 }}
      defaultSize={{ width: 1280, height: 800 }}
      minSize={{ width: 960, height: 600 }}
    >
      <View style={{ flex: 1 }}>
        <HostListScreen />
        <TransferDock />
        <Each of={authRequests().slice(0, 1)} key={(req) => req.id}>
          {(item) => (
            <AuthPromptDialog
              request={item()}
              onDone={() => authRequests.update((list) => list.slice(1))}
            />
          )}
        </Each>
      </View>
    </Window>
  );
}

mount(() => <App />);
