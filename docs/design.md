# Ferry 设计文档

> 版本：v1.0（2026-12-22）
> 状态：原始设计定稿。Phase 0 已落地较多内容，**当前实现以 README.md、docs/phase0-report.md 与源码为准**；本文中终端实现（已改用 Ghostty）、依赖选型（ureq / suppaftp）与部分数据表为设计初稿，尚未与实际代码逐项对齐。

Ferry 是一个面向开发者和运维的跨平台 SSH / 文件传输工作台：把**本机**和**所有远端主机**放进同一个界面，左边是主机，右边是终端与文件，拖拽即传。

- UI：**NSH (nsh 0.10.1) + TSX 布局**，使用 `nsh/base` 组件
- 原生后端：**Rust nshm（`ferry-native`）**
- 目标平台：macOS、Linux、Windows、iOS、Android
- 发布顺序：macOS → Windows / Linux → iOS / Android（代码与数据模型从第一天按五端设计）
- 同步：**WebDAV + 端到端加密**，单用户个人保险库
- 编辑范围：仅文本与代码文件

---

## 1. 已拍板的决策

| 主题 | 决策 |
|---|---|
| 用户 | 开发者、运维人员（个人使用） |
| 第一屏 | 主机列表 |
| 会话模型 | 一台主机一对多会话（多终端 tab / 分屏） |
| 文件面板 | 右侧侧边栏，与终端联动 |
| 同步 | WebDAV，个人保险库，多设备同步从第一天纳入数据模型 |
| 导出 | 支持加密导出；明文导出需二次确认 |
| 主机指纹 | TOFU；变化时阻断并询问，可确认后继续 |
| 凭据 | 由 app 管理，SSH 密码允许保存并同步（端到端加密） |
| SSH 认证 | MVP：密码、公钥（含 passphrase）、keyboard-interactive（2FA）；V1：ssh-agent、ProxyCommand、SSH 证书 |
| 跳板机 / 端口转发 | V1，含 ProxyJump、`-L` / `-R` / `-D` |
| FTP | V1，FTP / FTPS（显式、隐式） |
| 保活 / 自动重连 | 暂不做（仅手动重连） |
| 审计日志 | 不需要 |
| 编辑器 | 只做文本 / 代码；不做二进制、十六进制、图片 |
| 移动端 | 完整客户端（SSH / SFTP / FTP / 编辑 / 隧道前台），没有本机 shell |

---

## 2. NSH 能力边界

nsh 提供的是原生 UI 框架，不是 SSH 客户端或终端库。分工必须清楚：

| 能力 | 由谁提供 |
|---|---|
| TSX 布局、组件、状态 | NSH（信号 / `nsh/base`） |
| 终端渲染与输入（vte 模拟器、颜色、备用屏、滚动区、IME） | `nsh/base` 的 `Terminal` 组件 |
| 代码编辑器、冲突对比 | `nsh/base` 的 `Editor`、`DiffView` |
| 布局 / 导航 | `DockArea`、`ResizablePanelGroup`、`Tabs`、`NavStack`、`Sheet` |
| 列表 / 命令面板 | `DataTable`、`Tree`、`Command` |
| 弹窗 / 进度 | `AlertDialog`、`Dialog`、`Progress`、`Toast` |
| SSH / SFTP / FTP / PTY / 端口转发 | **自研 Rust nshm（`ferry-native`）** |
| SQLite、加密、Keychain / Keystore | **自研 Rust nshm** |
| WebDAV 同步 | **自研 Rust nshm** |

关键注意点：

1. `Terminal` **不启动进程、不建连接**。输出由 app 写入，输入通过 `onData` 交回 app，尺寸由 `onResize` 通知 app。
2. `Terminal` 的 `write_bytes` 只在 Rust 侧有，TSX 侧只有 `write`。终端输出可能把多字节 UTF-8 拆到两个 chunk 里，所以优先在 Rust 侧封装 `TerminalView`，由会话线程直接 `write_bytes`；Phase 0 验证可行后，TSX 只负责布局、按键栏和尺寸。
3. nsh 自带的 `Storage` 是 5 MB 的字符串 KV，**不能用作业务存储**；SQLite 通过 nshm 的 `rusqlite` 实现。
4. nsh 没有 Keychain / Keystore API，需要按平台在 Rust 中实现。
5. nsh 最低系统版本：macOS 14+、Windows 10 1809+、Linux GTK 4.14+、iOS 15+、Android API 26+。
6. Web 端不作为目标：浏览器没有原始 TCP 和本地进程。

---

## 3. 信息架构

### 3.1 桌面端

三栏布局，第一屏是主机列表：

```
┌──────────────┬────────────────────────────────────┬──────────────────┐
│ 主机          │ 工作区                              │ 文件侧边栏        │
│ 搜索/快速连接  │ 会话tab  编辑器tab  会话tab          │ 路径 / 跟随终端   │
│ 分组 / 标签    │ ┌──────────┬──────────┐            │ 文件树 / 列表     │
│ 最近 / 收藏    │ │ 终端     │ 终端     │            │ 上传 下载 新建    │
│              │ │          │          │            │ 队列入口          │
│ 传输          │ └──────────┴──────────┘            │                  │
│ 隧道 (V1)     │                                     │                  │
│ 设置          │                                     │                  │
└──────────────┴────────────────────────────────────┴──────────────────┘
```

- 左栏：主机列表（默认）、传输队列、隧道（V1）、设置。
- 主机行：连接状态、名称、`user@host:port`、标签、跳板标记；主操作“打开终端”，次操作“打开文件”。
- 主机右键菜单：编辑、复制、导入导出、删除、打开终端 / 文件。
- 工作区：每台主机可开多个会话（独立 SSH channel，共享一条连接）；终端可分屏；编辑器作为 tab 打开。
- 右侧文件面板：跟随当前活动终端所属主机；可拖宽、收起。
- 键盘：`mod+k` 打开命令面板（连接主机、切换会话、打开文件、V1 命令片段）。

### 3.2 移动端

- 底部导航：主机 / 传输 / 设置。
- 主机列表 → 会话页：终端全屏，顶部切换会话，底部扩展键栏（Esc、Ctrl、Alt、Tab、方向键）。
- 文件面板用 `Sheet`，编辑器全屏。
- 不提供本机 shell；本机文件通过系统文档选择器。
- 移动端隧道和同步只在前台运行；传输在前台进行，后台受限。

### 3.3 核心交互

**终端 ↔ 文件联动**
- 终端输出在进入模拟器前经过桥接层，解析 OSC 7（当前目录）与 OSC 133（提示符标记）。
- 文件面板默认“跟随活动终端”；`cd` 后自动切换目录。
- 拿不到 OSC 7 时回退到上次目录，并显示“手动指定”。
- 提供可选的 shell integration 安装（zsh / bash / fish），不修改用户配置；不安装也能用。
- 文件面板 → 终端：“在终端打开”会 `cd` 到该目录；拖文件到终端 = 上传到当前目录；编辑器保存后刷新列表。
- FTP 主机没有终端，不做联动。

**内置编辑器**
- 打开远端文件 → 拉取到本地缓存 → `Editor` 展示（50+ 语言高亮、查找替换）。
- 保存 → 先比较远端 mtime / size / hash → 未变则上传临时文件并原子重命名 → 变更则弹冲突框（覆盖 / 重新加载 / 另存为），用 `DiffView` 对比。
- 仅文本 / 代码：前 8 KB 含 NUL 视为二进制，拒绝编辑。
- 默认阈值：≤ 2 MB 直接打开；2–10 MB 需确认；> 10 MB 不进入编辑器（只提供下载）。
- 保留换行符；支持 UTF-8（含 BOM）、UTF-16、GBK。

**传输队列**
- 上传、下载、目录递归都进入同一个持久化队列，重启不丢。
- SFTP 使用 offset seek 续传；FTP 在服务器支持 `REST` 时续传。
- 先写 `.ferry-part` 临时文件，完成后重命名。
- 冲突策略：询问 / 覆盖 / 跳过 / 重命名 / 仅较新覆盖；目录任务可“应用到全部”。
- 流式复制在 Rust 内完成，字节不经过 TSX；TSX 只收节流后的进度事件。

**跳板机与端口转发（V1）**
- 跳板机为有序 `jump_ids` 链，逐跳 `direct-tcpip`，每跳独立认证与主机指纹校验。
- 支持 `-L`、`-R`、`-D`（SOCKS5），作为主机下的配置持久化，可随连接启动。
- 不做自动重连与保活；断线后由用户手动重连。

---

## 4. 技术架构

```
TSX UI（App.tsx / features / nsh-base）
   │  .nsh/types 生成的类型化绑定
   ▼
ferry-native（Rust nshm，#[native_module("ferry-native")]）
   ├─ VaultService      主密钥、凭据加解密、导出
   ├─ HostService       主机、分组、known_hosts、ssh config 导入
   ├─ SessionManager    SSH 连接复用、本地 PTY、会话状态
   ├─ TerminalBridge    字节流、OSC 解析、尺寸 / 标题事件
   ├─ FileService       Local / SFTP / FTP(FTPS) 统一接口
   ├─ TransferQueue     持久化任务、续传、冲突、进度
   ├─ EditorService     缓存、保存、冲突检测
   ├─ TunnelService     跳板、-L / -R / -D（V1）
   ├─ WebDavTransport   PROPFIND / PUT / MOVE / DELETE 等
   ├─ SyncEngine        HLC、操作日志、分段、合并
   └─ Db                SQLite（rusqlite + 迁移）
```

### 4.1 协议与 Rust 依赖

| 能力 | 选型 | 备注 |
|---|---|---|
| SSH | `russh` | 纯 Rust，跨平台编译友好；跳板、转发、agent |
| SFTP | `russh-sftp` | 复用 SSH 连接 |
| FTP / FTPS | `suppaftp` + rustls | 显式 / 隐式 FTPS、REST 续传 |
| 本机 PTY | `portable-pty` | 仅桌面端；Windows 走 ConPTY |
| SQLite | `rusqlite`（bundled） | 所有 DB 操作走 `blocking` |
| 加密 | `argon2` + `chacha20poly1305` + `hkdf` + `zeroize` | 同步加密与凭据 |
| WebDAV / HTTP | `reqwest` + rustls + `quick-xml` | 最小 WebDAV 客户端 |
| 哈希 / 编码 | `sha2`、`encoding_rs` | 指纹、GBK / UTF-16 |

### 4.2 关键数据流

**终端**
```
russh / portable-pty → ferry-native 读取线程 → TerminalView（Rust 侧 write_bytes）→ 屏幕
按键 onData → SessionHandle.write → SSH channel / PTY
onResize → window_change / pty resize
```

**文件与编辑**
```
FilePanel（TSX）→ FileService（Rust）→ SFTP / FTP / 本地
保存：Editor → 远端 stat 比较 → 上传临时文件 → rename
```

### 4.3 会话与连接

- 同一主机的多个终端、SFTP、隧道共用一条 SSH 连接（一个 `SshConnection`），按 channel 多路复用；连接断开时该主机所有会话标记为断开。
- 每个终端会话保存自己的 cwd（来自 OSC 7）、标题、活动状态；文件名、布局保存在本地工作区状态。
- 应用重启后恢复 tab 与布局，但**不自动连接**。
- 移动端不创建本地 PTY；FTP 主机只显示文件面板。

---

## 5. 数据模型（SQLite）

同步实体统一带 `id`（UUIDv7）、`hlc`、`deleted_at`（tombstone）：

| 表 | 关键字段 |
|---|---|
| `hosts` | id, name, protocol(ssh/ftp/ftps/local), hostname, port, username, credential_id, group_id, tags_json, jump_ids_json, ftp_mode, created_at, updated_at, hlc, deleted_at |
| `groups` | id, name, parent_id, sort, hlc, deleted_at |
| `credentials` | id, kind(password/private_key/key_passphrase), label, public_json, fingerprint, encrypted_secret, hlc, deleted_at |
| `known_hosts` | id, host, port, key_type, public_key, fingerprint, verified_at, hlc, deleted_at |
| `port_forwards` | id, host_id, kind(local/remote/dynamic), bind_host, bind_port, target_host, target_port, auto_start, hlc, deleted_at |
| `snippets`（V1） | id, name, command, hlc, deleted_at |
| `change_log` | seq, entity, entity_id, hlc, op, base_hlc |
| `sync_state` | 本机 device_id、每个远端设备的游标、vault_id、last_sync_at |
| `transfers`（本地） | 源、目标、总大小、已完成、状态、临时路径、错误 |
| `workspace_state`（本地） | 打开的 tab、布局、侧边栏宽度 |

- 同步范围：主机、分组、凭据、known_hosts、端口转发、设置、V1 命令片段。
- 不同步：工作区布局、传输历史、终端内容。
- 所有 SSH 密码、私钥、passphrase 只以密文写入 `credentials.encrypted_secret`。

---

## 6. WebDAV 端到端同步

### 6.1 设计原则

1. **不需要服务端逻辑**：只使用 WebDAV 的文件语义（PROPFIND、MKCOL、PUT、GET、MOVE、DELETE）。
2. **每台设备只写自己的目录**：不修改别人的文件，不依赖锁，不依赖服务端合并。
3. **不可变分段 + 追加日志**：每次上传都是新文件，写完不再改。
4. **端到端加密**：服务端只看到密文、分段大小、时间和随机 ID。
5. **为什么不用“整库上传一个加密 SQLite”**：每次改动上传全库、容易产生整文件冲突，弱 WebDAV 实现的 `If-Match` 也不可靠。分段日志没有这个问题。

### 6.2 远端目录

```
<WebDAV 根目录>/ferry/<vault_id>/
  vault.json                              # 加密的保险库头（KDF 参数、包裹后的 VaultKey）
  devices/<device_id>/
    op-<seq20>-<uuid>.fseg                # 不可变增量段
  snap/<hlc>-<device_id>.fseg             # 全量快照（V1 压缩时启用）
```

- `vault_id`、`device_id` 均为随机 UUID，不包含用户名、邮箱或机器名。
- 设备只写 `devices/<自己的 device_id>/`。
- 文件名包含序号，便于按序拉取；内容仍受 AEAD 保护。

### 6.3 密钥

```
主口令 ──Argon2id(salt)──▶ KEK ──AEAD 包裹──▶ VaultKey（随机 32 字节）
VaultKey ──HKDF("ferry-seg-v1", vault_id, device_id, seq)──▶ 分段密钥
```

- `vault.json`：版本、vault_id、Argon2id 参数与 salt、被包裹的 VaultKey；主口令不上传。
- 分段：`XChaCha20-Poly1305`，随机 nonce；AAD 绑定 magic、vault_id、device_id、seq、HLC 范围。
- 段内记录：整条记录加密（主机名、地址、用户名、凭据密文都在密文里）。
- 解锁后 VaultKey 可缓存在系统安全存储中（可用生物识别解锁）。
- **忘记主口令无法找回**，只能依赖导出的恢复密钥；UI 必须明确提示。

### 6.4 分段格式

```
magic "FSEG1" | header(CBOR) | nonce | ciphertext | tag
header = { version, vault_id, device_id, seq, hlc_min, hlc_max, created_at }
payload = [ { entity, entity_id, op: put|delete, hlc, base_hlc, record|null }, ... ]
```

- 片段：最多 64 条操作或 256 KB，本地变更后 2 秒合并上传（或手动同步立即上传）。
- 上传：先 `PUT op-<seq>-<uuid>.part`，再 `MOVE` 到最终名（`Overwrite: F`）；如果服务器不支持或有异常，退回直接 `PUT` 最终名。
- 读取方对每个文件做 AEAD 校验，解析失败视为未完成文件，跳过并重试，不推进游标。

### 6.5 同步流程

- 本地修改：先落本地 SQLite，立即生效；追加到 `change_log`，批量上传到自己的目录。
- 拉取：对自己的目录之外所有设备目录发 PROPFIND，按 `seq` 连续拉取 `seq > 本地游标` 的新段；乱序段先缓存，出现缺口不推进游标。
- 合并：按 `(hlc, device_id)` 排序应用；记录级 LWW（Last-Write-Wins）。
- 并发编辑同一主机：后到的 HLC 生效；本地显示提示“主机 X 已在另一台设备更新”。删除使用 tombstone，不物理删除记录。
- 游标推进：只有在段被成功解密、校验、应用后才持久化；失败自动重试。
- 触发时机：解锁后、本地变更后 2 秒、回到前台、手动同步；移动端不做后台同步。
- 失败处理：网络错误指数退避；配额满 / 认证失败在同步状态区明确提示，不丢本地数据。

### 6.6 新设备加入

1. 输入 WebDAV 地址、账号、应用专用密码。
2. 输入 `vault_id` 与主口令（或扫旧设备二维码，二维码只带连接信息与 vault_id）。
3. 读取 `vault.json` → Argon2id 派生 KEK → 解开 VaultKey。
4. 拉取全部设备目录；有快照则先快照再增量；没有则拉全部历史段。
5. 在本机创建 `device_id`，之后只写自己的目录。

### 6.7 压缩与保留

- MVP 不压缩、不删除旧段，个人使用成本可接受。
- V1 引入 `snap/`：设备把当前完整视图写成加密快照；快照覆盖并超过保留期（例如 30 天）的旧段可以清理；游标落后于清理点的设备从最新快照重建，再应用快照之后的增量。
- tombstone 保留在快照中，避免新设备复活已删除记录。

### 6.8 WebDAV 兼容性与限制

- 认证先做 HTTP Basic（Nextcloud / ownCloud / 坚果云等使用应用专用密码）；Digest 视测试结果再补。
- 必须 HTTPS；自签名证书需要用户显式确认。
- 不依赖 WebDAV LOCK、SEARCH、REPORT 等可选能力。
- Phase 0 用至少两个真实 WebDAV 服务验证 PROPFIND、MOVE、中文路径、TLS、重定向。
- WebDAV 账号密码默认只存本机安全存储；可选项“加密同步到保险库”，默认关闭，避免丢失设备后同步凭据一并泄露。
- 丢失设备：移除该设备的 WebDAV 授权；如需彻底吊销解密能力，需轮换 VaultKey 并重写数据（V2）。

---

## 7. 安全模型

- 凭据明文只存在于内存；UI 默认不回显已保存密码。
- 主机指纹：首次连接 TOFU；发现变化时**阻断连接**，弹窗显示旧 / 新 SHA-256 指纹，选项为“仅本次继续 / 更新并继续 / 取消”，绝不静默更新。
- OpenSSH 兼容：
  - 导入 `~/.ssh/config`（Host、HostName、User、Port、IdentityFile、ProxyJump、ProxyCommand、ForwardAgent、LocalForward、RemoteForward、DynamicForward、Include 等），只做快照导入，DB 是唯一事实来源，不写回配置文件；不支持的指令显式列出，不静默丢弃。
  - 导入 `known_hosts`（含哈希主机名）与 OpenSSH / PEM 私钥；V1 支持 PuTTY `.ppk`。
- keyboard-interactive：服务器发起的一次或多次提示（如密码 + 验证码），按提示逐项输入，非回显字段掩码显示；放在 MVP。
- Agent forwarding 默认关闭；ssh-agent 与 ProxyCommand 在 V1（ProxyCommand 仅桌面端，因为需要起本地进程）。
- 导出：
  - 默认加密 `.ferryvault`（vault 头 + 快照）；
  - 明文 JSON / ssh config 导出需要二次确认；
  - 不记录审计日志与终端内容。

---

## 8. 功能范围

### Phase 0：技术验证（先做）

1. `nsh init --template mixed` 起项目，验证 TSX + nshm 异步事件流。
2. `russh` 连真实主机，输出经桥接写入 `Terminal`；测 `vim` / `htop` / `tmux` / 大输出 / 中文输入与 IME。
3. 验证 `russh`、`rusqlite`、安全存储、`portable-pty` 在 macOS / Windows / Linux / iOS / Android 的编译和运行。
4. `Editor` 打开远端文件、保存、冲突的最小闭环。
5. WebDAV 两个真实服务上的 PROPFIND / MOVE / 条件写入测试。

### MVP：日常可用

- 保险库、SQLite、迁移、加密导出 / 导入
- 主机 CRUD、分组、标签、搜索、快速连接、ssh config 与 known_hosts 导入
- 认证：密码、公钥（含 passphrase）、keyboard-interactive（2FA）
- 主机指纹 TOFU 与变更确认
- 桌面端本机终端 + SSH 终端；多会话、分屏、多 tab
- 右侧 SFTP 文件面板：浏览、上传下载、拖拽、新建 / 重命名 / 删除 / 改权限
- 传输队列：进度、重试、暂停、续传、冲突处理
- 内置编辑器（文本 / 代码）与保存冲突检测
- 终端 ↔ 文件联动（OSC 7）
- 工作区恢复（恢复 tab，不自动重连）
- HLC、change_log、AEAD 数据结构就位；WebDAV 同步引擎可先用导出验证

### V1

- WebDAV 同步（分段日志、多设备、冲突提示、同步状态 UI）
- 跳板机、`-L` / `-R` / `-D` 端口转发
- FTP / FTPS
- ssh-agent、ProxyCommand、SSH 证书、PuTTY 密钥
- 命令片段、快捷命令、搜索历史
- 断线提示与手动重连
- 快照压缩（同步优化）

### V2

- 远端到远端传输、移动端后台传输
- 团队共享（会改变密钥与权限模型，当前明确不做）
- 同步密钥轮换 / 设备吊销
- 更多协议与终端能力

---

## 9. 平台与发布

| 能力 | macOS / Windows / Linux | iOS / Android |
|---|---|---|
| 本机 PTY 终端 | ✅ | ❌ |
| SSH 终端、多会话 | ✅ | ✅ |
| SFTP / FTP / 文件面板 | ✅ | ✅ |
| 内置编辑器 | ✅ | ✅ |
| 跳板机 / 端口转发 | ✅ | ✅（仅前台） |
| 后台传输 | ✅ | ⚠️ 前台进行 |
| WebDAV 同步 | ✅ | ✅（前台触发） |
| 本机文件 | ✅ | 文档选择器 |

发布顺序：macOS MVP → Windows / Linux → iOS / Android。nshm 与数据模型在 Phase 0 起就按五端约束设计，避免后续重写。

---

## 10. 待验证的默认参数

- 编辑器：≤ 2 MB 直接打开，2–10 MB 确认，> 10 MB 只下载；可按后续反馈调整。
- 终端 scrollback：默认 10,000 行（nsh 默认 1,000），注意内存。
- SSH 传输读取缓冲：16–64 KB，终端输出批处理与背压策略在 Phase 0 实测确定。
- 同步分段：64 条 / 256 KB / 2 秒；HLC 时钟偏差处理使用标准 HLC 更新规则。
- WebDAV 路径根目录名称、是否可配置前缀在实现时确定（默认 `ferry/`）。

---

## 11. 实现进展（2026-12-22，Phase 0）

已实现并验证（真实本地 OpenSSH + `nsh test`，详见 `docs/phase0-report.md`）：

- NSH mixed 工程：`App.tsx` + `src/` TSX + `ext/ferry-native` nshm
- 主机列表 / 搜索 / 新建 / 编辑 / 删除，SQLite 持久化，凭据本地加密（Phase 0 为 0600 密钥文件占位）
- SSH 终端：密码 / 公钥 / SSH agent 认证、PTY、输入、resize、OSC 7 cwd、OSC 0/2 标题、TOFU 主机指纹与变化确认
- SFTP / 本机 / FTP / FTPS 文件侧边栏：列表、上级、刷新、新建目录 / 文件、上传（原生选择器 + 拖拽）、下载、重命名、删除、chmod、跟随终端 cwd；文件拖到终端区域即上传
- 传输队列：Rust 侧任务与并发、进度、暂停 / 继续、取消、失败重试、SQLite 持久化与重启续传、全局限速、临时文件续传、覆盖 / 跳过 / 重命名冲突策略；全局队列浮窗
- 内置编辑器：打开 UTF-8 文本、编辑、保存（临时文件 + rename）、mtime/size 冲突检测与确认弹窗
- 未保存修改确认
- 多会话 tab、左右分屏、跳板机链、端口转发（-L / -R / -D）、FTP / FTPS、本机 PTY、WebDAV 端到端加密同步
- Ghostty 终端 OSC 52 程序写剪贴板、滚轮平滑滚动；同一主机终端 tab 共享一条 SSH 连接（多 PTY channel）；最多 4 pane 的横向分屏可拖拽调整比例；SFTP 操作按主机复用 SSH 连接
- 工作区恢复：按主机保存 tab 数量 / 标题 / 当前 tab / 分屏 / 文件栏开关 / 编辑器路径，重新打开主机时恢复；应用启动仍先显示主机列表
- 编辑器编码：UTF-8 / UTF-16 LE / BE / GBK、BOM、LF / CRLF / CR 检测与保存恢复，标题栏可切换
- WebDAV 同步：本地变更后约 6 秒自动触发；按 HLC 增量推送、每 20 次推送全量快照并清理本设备旧分段；Basic / Digest 认证，重定向保留同主机认证，自签名证书可用环境变量临时放行
- 手机窄屏布局：主机列表换行、SSH 文件抽屉、FTP 文件 / 编辑切换、隐藏分屏入口
- 加密保险库导出 / 导入：`.ferryvault` 使用 Argon2id + XChaCha20-Poly1305，主口令与一次性恢复密钥双包裹，支持合并 / 覆盖导入
- 主机分组 / 标签 / 收藏 / 最近连接：分组分区、分组与标签筛选、收藏星标、最近使用排序；分组 / 标签 / 收藏参与同步，最近使用仅本地
- SSH agent 认证（macOS/Linux `SSH_AUTH_SOCK`，Windows OpenSSH named pipe）
- OpenSSH config / known_hosts 导入：Host、HostName、User、Port、IdentityFile、IdentityAgent、ProxyJump、LocalForward、RemoteForward、DynamicForward；Include 支持通配展开，常见 ProxyCommand 转为跳板机 / 直连，其余显式提示跳过

**依赖版本修正**：因为 nsh 0.10.1 的 `nsh-js`（quickjs-jit-stdlib）需要 `rsa 0.10.0-rc.19` 的 `sha2` feature、`nsh-gpu` 固定 `wasm-bindgen =0.2.129`，当前固定：

- `russh = "0.54"`（解析 0.54.5；不使用 0.65，它依赖 rsa 0.10 稳定版）
- `russh-sftp = "2.4"`（不使用 4.0，它的 wasm 依赖要求 wasm-bindgen-futures 0.4.80）

后续升级 nsh / russh 前先跑 `nsh check` 验证依赖解析。

后续追加（同日）：已实现本机 PTY 终端、FTP / FTPS、跳板机、端口转发、Ghostty 终端组件、WebDAV 端到端加密同步、文件上传下载与传输队列。

尚未覆盖：超大目录入队时的后台展开、FTPS 私有 CA 的设置 UI、任意 ProxyCommand 执行、`Match` 导入、哈希 known_hosts 还原、更多编码（Shift-JIS / Latin-1）、系统 Keychain、真实 Nextcloud / 坚果云验证、移动端真机与商店构建。
