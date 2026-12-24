# Phase 0 验证报告

日期：2026-12-22
环境：macOS，nsh 0.10.1，Rust 1.100.1，本地临时 OpenSSH 10.6p1（127.0.0.1:22222）

> **说明**：本文记录 Phase 0 首轮验证快照。部分早期限制（如 `nsh/base Terminal` 桥接、先删后 rename、单次 SFTP 连接、无 `known_hosts` 导入、无 `keyboard-interactive`、无多会话/分屏）已在后续迭代中解决，最新功能列表见 [README.md](../README.md)。

## 结论

Phase 0 的核心链路已跑通，并有真实端到端验证：

1. `nsh check`：Rust nshm 编译、TSX 类型检查通过。
2. 主机列表 / 新建主机：`nsh test` headless 用例通过（SQLite 持久化、加密保存凭据）。
3. 真实 SSH：连接本地临时 sshd，公钥（ed25519）认证成功，终端进入 shell，收到登录提示与 zsh 提示符。
4. 真实 SFTP：同一主机通过 SFTP 列出登录用户 home 目录与文件属性。
5. 内置编辑器：在右侧文件栏进入目录、点击 `hello.ts`、`Editor` 显示内容；键盘输入修改后点保存，经临时文件 + rename 写回；远端文件内容实际发生变化，界面显示“已保存”。

端到端测试使用临时 sshd、临时密钥、临时用户目录与临时测试文件，验证后已全部清理，没有写进仓库。

## 验证到的实现细节

### 终端桥接（当前实现）

- `SshSession.connect(hostId, cols, rows, trust)` 在独立线程的 tokio current-thread runtime 中运行 russh。
- 输出通过 tokio unbounded channel 发回 nsh 引擎线程上的 pump task，再投递到 `onData` 回调。
- 回调内调用 `Terminal` 的 TSX `ref.write(string)`；Rust 侧做增量 UTF-8 解码，避免多字节字符被 chunk 边界截断。
- 输入 `onData` → `SshSession.write` → `ChannelWriteHalf::data`；`onResize` → `window_change`。
- OSC 7 解析出 cwd，驱动文件侧边栏跟随；OSC 0/2 更新会话标题。

**后续优化点**：尚未做 Rust 侧 `TerminalView` 封装（`write_bytes` 直接写）。当前 TSX 路径在真实 shell 下可用，但大输出吞吐/性能还没测；MVP 前应完成该验证或封装。

### 数据与安全（Phase 0 临时方案）

- 数据目录：优先 `nsh_core::data_dir()`；headless 测试环境返回 `None`，fallback 到每用户目录（macOS 为 `~/Library/Application Support/Ferry`）。
- 数据库：`ferry.db`，WAL + busy_timeout 3000ms。
- 凭据：`local.key`（32 字节，0600）+ XChaCha20-Poly1305；**不是最终方案**，MVP 要换成系统 Keychain / Credential Manager / Secret Service / Keystore。
- 主机指纹：首次连接写入 `known_hosts`；变化时 `check_server_key` 拒绝连接，并把新旧指纹编码成 `HOST_KEY_CHANGED:{json}` 回传 UI；UI 可重连为 `once`（仅本次）或 `update`（更新保存）。
- 并发 TOFU：终端连接与 SFTP 连接同时首次连接时可能同时看到“无记录”；已改为 `INSERT OR IGNORE` 后回读比较，避免 UNIQUE 冲突导致第二条连接报 `Unknown server key`。

### 编辑器保存

- 读取上限 2 MB；前 8 KB 含 NUL 判为二进制；只接受 UTF-8。
- 保存前比较远端 `mtime` 与 `size`；冲突返回 `CONFLICT:{size,mtime}`，UI 提供覆盖保存 / 重新加载 / 取消。
- 写入 `.<name>.ferry-part-<uuid>` 后 `rename`；部分服务器不支持覆盖 rename 时退化为删除目标再 rename（后续再按服务器能力优化）。

## 依赖踩坑（重要）

`nsh 0.10.1` 在 `nsh check` 时会为移动端构建描述 crate，把 `nsh-js` → `quickjs-jit-stdlib` 纳入解析：

1. `quickjs-jit-stdlib 0.15.1` 要求 `rsa 0.10.0-rc.19` 且启用 `rsa/sha2`；最新 `russh 0.65` 要求 `rsa ^0.10` 稳定版（稳定版已移除 `sha2` feature），二者无法共存。
   - 处理：固定 `russh = "0.54"`（解析为 0.54.5，依赖 `rsa 0.9`）。代码按 0.54 API 编写（`check_server_key` 直接收 `&PublicKey`，写数据用 `data(&[u8])`）。
2. `russh-sftp 4.0.0` 的 wasm 依赖 `wasm-bindgen-futures 0.4.80` 拉高 `wasm-bindgen`，与 `nsh-gpu` 固定的 `wasm-bindgen =0.2.129` 冲突。
   - 处理：固定 `russh-sftp = "2.4"`（兼容当前用到的 `SftpSession` / `DirEntry` / `File` API）。

升级 nsh 或 russh 版本前先跑 `nsh check`，确认 Cargo 解析仍通过。

## 其他发现

- headless 测试默认视口是手机宽度（390pt）；桌面三栏工作区的测试要 `open("./App.tsx", { width: 1280, height: 800 })`，否则保存按钮会被右侧文件栏盖住导致 `ERR_NSH_TEST_COVERED`。
- `Editor` 的 `autoFocus` 在打开文件时自动聚焦，便于键盘直接编辑；headless 下用 `app.keyboard.press(...)` 可驱动。
- Terminal 文本在 headless 的 `app.texts()` 中会按渲染 span 拆碎，适合用状态文案（“已连接”）或 `Terminal.text()` ref 做断言，不宜直接匹配整行。
- `nsh check` 目前对 `ferry-native` 的 cargo check 与随后 nsh host 构建会各跑一次，首次耗时较长，之后增量很快。

## 下一阶段建议

1. WebDAV 客户端最小验证（PROPFIND / MKCOL / PUT / MOVE / DELETE、Basic Auth、TLS）与两个真实服务兼容性测试；SYNC 引擎放在 V1。
2. 本机 PTY 终端（`portable-pty`，仅桌面端）。
3. 多会话 / 分屏 / workspace 状态持久化。
4. 凭据存储换系统安全存储；`known_hosts` 导入；`keyboard-interactive`。
5. 大文件 / 大输出 / 中文输入与 TUI（vim、htop、tmux）实测。

## 复现真实 sshd 验证（可选）

临时启动本地 sshd（不修改系统配置）：

```sh
TMP=$(mktemp -d /tmp/ferry-sshd.XXXXXX)
ssh-keygen -t ed25519 -f "$TMP/host_key" -N "" -q
ssh-keygen -t ed25519 -f "$TMP/client_key" -N "" -q
cp "$TMP/client_key.pub" "$TMP/authorized_keys" && chmod 600 "$TMP/authorized_keys"
cat > "$TMP/sshd_config" <<EOF
Port 22222
ListenAddress 127.0.0.1
HostKey $TMP/host_key
PidFile $TMP/sshd.pid
AuthorizedKeysFile $TMP/authorized_keys
PubkeyAuthentication yes
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
StrictModes no
Subsystem sftp internal-sftp
EOF
/usr/sbin/sshd -f "$TMP/sshd_config" -E "$TMP/sshd.log"
```

随后在 app 中新建主机 `127.0.0.1:22222`，用户名填当前用户，私钥选 `$TMP/client_key`。验证结束后 `kill $(cat "$TMP/sshd.pid") && rm -rf "$TMP"`。


---

## 追加进展（同一天）

### 本机终端（桌面 PTY）

- 新增 `LocalSession`（`ext/ferry-native/src/local.rs`），通过 `portable-pty` 打开 PTY 并启动 `$SHELL`（Windows 默认 `powershell.exe`），复用 SSH 会话的 `SessionEvents` 与 `OutputProcessor`（UTF-8 增量解码、OSC 7 / OSC 0/2）。
- 依赖只在非 iOS / Android / wasm 的桌面目标引入；移动端调用 `LocalSession.connect` 返回“本机终端仅支持桌面端”。
- 主机列表顶部增加内置“本机终端”入口（伪主机 `id = "__local__"`），不写入 SQLite。
- `Workspace` 对本机模式改用 `Ferry.localList/localRead/localWrite/localMkdir/localDelete`（`src/local_fs.rs`），其余终端/编辑器/冲突弹窗逻辑与 SSH 主机共用。
- 验证：headless 测试点击“打开本机终端”后显示“已连接”，本机文件侧边栏正常列出 home；在临时本机目录打开 `hello.ts`、键盘插入字符、保存后本地文件实际变化。

### WebDAV 最小客户端验证

- 新增 `src/webdav.rs`，使用 `ureq`（开启 `allow_non_standard_methods(true)`）+ Basic Auth；只允许 HTTPS，localhost 例外。
- `Ferry.webdavProbe(url, username, password)` 依次验证 PROPFIND（基础目录）、MKCOL、PUT、GET 内容一致、PROPFIND Depth 1 列表、MOVE（是否支持）、并清理 probe 文件与目录。
- 新增顶栏“WebDAV 测试”弹窗（`src/WebDavDialog.tsx`），目前只做连通性测试，不保存配置、不同步业务数据。
- 验证：使用临时 Python mock WebDAV 服务（支持 PROPFIND/MKCOL/PUT/GET/MOVE/DELETE + Basic）跑通 UI 测试，返回 `MOVE：支持；清理：完成`。
- 尚未对真实 WebDAV 服务（Nextcloud / ownCloud / 坚果云等）做兼容性验证；真实服务上的重定向、Digest 认证、自签名证书、中文路径仍需后续测试。

### 踩坑

- `ureq 3.x` 默认拒绝非标准 HTTP 方法（PROPFIND 等），必须在 Agent config 设置 `allow_non_standard_methods(true)`；否则报 `PROPFIND not valid for HTTP version HTTP/1.1`。
- 清理阶段必须无条件尝试删除原文件和 MOVE 后的文件（404 视为已清理），否则 MOVE 后 GET 失败会把 probe 文件留在服务器上。


---

## 追加进展（第二轮）

- **SSH keyboard-interactive（2FA / OTP）**：russh 的 `authenticate_keyboard_interactive_start/respond` 已接入。密码认证模式会先尝试 keyboard-interactive，服务器不支持时回退普通密码。Rust 侧通过 `auth` 模块把 `InfoRequest` 以 `OutEvent::AuthPrompt` 发到引擎线程，由 TSX 全局 `Ferry.onAuthPrompt` 回调展示 `AuthPromptDialog`，逐项收集答案后用 `Ferry.respondAuth` 返回；取消用 `Ferry.cancelAuth`。尚未用真实 2FA 服务器做端到端验证。
- **终端输出直连**：会话输出按 `terminalId` 直接投递给 `FerryTerminal`，不再经过 TSX；输入/查询回复仍走事件。
- **多会话与分屏**：同一主机多终端 tab；左右两栏分屏，点击 pane 切换活动 pane；每个会话独立连接/状态/搜索。分屏暂不支持拖拽调整宽度。
- **真实 TUI 验证**：`htop` 在真实 AppKit 窗口正常渲染与退出。
- **链接**：支持 OSC 8 与明文 URL，Ctrl/Cmd+点击调用 `openUrl`；拖拽选区支持越界自动滚动。

- **跳板机（Jump Host）**：`hosts` 表新增 `jump_ids_json`（自动迁移旧库）；主机弹窗可按点击顺序选择跳板机；连接时依次通过 `direct-tcpip` 建链，每一跳独立做主机指纹校验与认证（支持密码 / 公钥 / keyboard-interactive），并保留跳板连接句柄直到会话结束；SSH 终端与 SFTP 共用该链路。已用两个临时本地 sshd 做端到端验证：经跳板 22230 连接目标 22231，输入命令在目标机创建文件成功。限制：忽略跳板机自身配置的 jump_ids；最多 8 跳；尚未支持 ssh config 的 ProxyJump 导入与端口转发。
- **端口转发（-L / -R / -D）**：新增 `port_forwards` 表与 `tunnels.rs`；工作区“转发”弹窗可增删改、启动、停止，并轮询运行状态。每个转发使用独立线程 + SSH 连接（支持已配置的跳板机；隧道连接不做 keyboard-interactive 2FA）。`-L` 本地监听后对每个连接打开 `direct-tcpip`；`-D` 实现无认证 SOCKS5（CONNECT，支持 IPv4 / 域名 / IPv6）；`-R` 通过 `tcpip_forward` 注册并把服务端 `forwarded-tcpip` 通道桥接到本地目标。端到端验证：临时 sshd + 本地 HTTP 服务，三种转发分别通过终端 curl 取回 HTML / TUNNEL_OK。限制：未实现 autoStart 自动启动、SOCKS5 认证与 UDP；应用退出即停止。
- **FTP / FTPS**：`hosts` 新增 `protocol`（ssh/ftp/ftps，自动迁移旧库）；`ftp.rs` 用 suppaftp 实现列表 / 读取 / 保存（临时文件 + rename）/ 建目录 / 删除；FTPS 为显式 TLS（rustls + webpki-roots）。`FtpWorkspace` 提供独立文件浏览 + 编辑器（FTP 无终端）。已用临时 mock FTP 服务验证登录、目录浏览、进入子目录、上级、编辑器打开并保存回写。限制：仅密码认证；未实现隐式 FTPS 与 FTPS 端到端验证；每次操作新建连接。
- **WebDAV 同步引擎（端到端加密）**：`sync.rs` + `sync_config` 表；vault.json 保存 Argon2id 派生的 KEK 包裹的随机 VaultKey；每个设备向 `ferry/<vault>/devices/<device>/` 追加不可变加密分段 `op-<seq>-<uuid>.fseg`，分段使用 HKDF 派生密钥 + XChaCha20-Poly1305 加密整份状态；每条记录带 HLC，应用远端记录时按 HLC LWW，删除使用软删除 tombstone。同步范围为 hosts（含解密后的密码/口令重新放入加密分段）、port_forwards、known_hosts。WebDAV 账号密码与本地缓存的 VaultKey 用本机密钥加密存储。已用临时 mock WebDAV 服务做双设备端到端验证：设备 A 创建保险库并推送 1 个分段，设备 B 用 Vault ID + 主口令加入，拉取 1 个分段后主机列表出现 A 的主机；远端文件均为密文。限制：当前每次同步推送全量状态分段（未实现 change_log 增量与快照压缩）；仅手动同步；无导出/导入 UI；未对真实 Nextcloud/坚果云验证。

---

## 追加进展（文件上传 / 下载与传输队列）

### 传输后端

- 新增 `transfers.rs`：全局传输任务表 + 最多 2 个并发 worker；任务状态 `queued / running / done / error / cancelled / skipped`，记录方向、后端、源/目标路径、已传字节、总字节、错误与时间戳。
- 新增 `sftp_xfer.rs`、`ftp_xfer.rs`、`local_xfer.rs`：分别实现 SFTP、FTP/FTPS、本机文件的上传和下载。
  - 先写 `.ferry-part-<job>` 临时文件，完成后 rename；失败重试时按临时文件大小续传。
  - 上传支持本机路径与内存字节（系统文件选择器）；下载由调用方给出本机路径。
  - 冲突策略：`overwrite`、`skip`、`rename`（自动生成 `name (1).ext`）。
  - 拖入目录时按文件展开为多个任务；下载目录时先递归列出远端文件，再按文件入队。
- `Ferry` 新增 `transferEnqueueUris`、`transferEnqueueBytes`、`transferEnqueueDownload`、`transferList`、`transferCancel`、`transferRetry`、`transferRemove`、`transferClearFinished`、`defaultDownloadPath`，以及 `sftpRename` / `ftpRename` / `localRename`。

### 文件面板

- 抽出 `src/FilePanel.tsx`，SSH / 本机 / FTP 共用：
  - 浏览、上级、刷新、新建目录、新建文件
  - “上传”按钮（`Picker.pickFiles`，≤ 64 MB；更大的文件提示拖入）
  - 拖入文件或目录（`onFileDrop` 的 `file:` URI 由 Rust 直接读取，不经过 JS 内存）
  - 每行 `⋯` 菜单：打开、下载、重命名、删除
  - 删除确认、重命名对话框
  - 重命名 / 删除当前编辑器打开的文件时，工作区同步更新路径或关闭编辑器
- 新增 `src/TransferDock.tsx`：全局浮窗轮询 `transferList`，显示任务进度、取消、重试、移除、清除已完成；无任务时不显示。
- 所有 Dialog 弹窗加 `margin: "auto"`，修复真实 AppKit 下弹窗贴在左上角的问题。

### 验证

- 永久 headless 测试：
  - `Transfer.test.tsx`：新建目录 / 文件 → 编辑器保存 → 拖到同目录触发重命名冲突 → 队列完成 → 打开副本校验内容 → 通过 UI 清理。
  - `Download.test.tsx`：用 `modules` 替换系统保存对话框返回值 → 下载 → 从本机文件面板打开下载文件校验内容 → 清理。
- 临时 SFTP 端到端（临时 sshd 127.0.0.1:22250，密钥认证）：
  - 拖拽上传、远端编辑器打开校验、下载到本机文件夹、远端删除、本机打开下载文件校验。通过。
- 临时 FTP 端到端（临时 pyftpdlib 127.0.0.1:22251，`ferry/ferrypass`，读写权限）：
  - 上传、打开校验、下载、本机校验、远端删除。通过。
  - 发现 suppaftp 默认 ASCII 模式下 pyftpdlib 拒绝 `SIZE`（`550 SIZE not allowed in ASCII mode`），连接后统一 `TYPE I` 修复；二进制模式也避免换行转换。
- 真实 AppKit 截图检查发现并修复：
  - 文件面板 wrapper 没有 `flex: 1`，列表高度塌成 0；现在面板填满工作区高度。
  - Dialog 弹窗默认贴在窗口左上角；统一 `margin: "auto"` 居中。
  - 传输浮窗原先与文件面板底部提示重叠，已移到窗口左下角；队列列表高度按任务数自适应。
- 临时 sshd、FTP 服务、密钥、测试主机、测试目录与临时测试文件均已在验证后清理；仓库只保留不依赖外部服务的 `Transfer.test.tsx` 与 `Download.test.tsx`。

### 已知限制

- 队列只存在内存中，应用重启后丢失；未实现暂停 / 限速 / 重启续传（失败重试可续传当前临时文件）。
- 目录上传是“合并”语义：目标目录已存在时复用，不会给根目录自动改名；目录内文件仍按冲突策略处理。
- 目录下载在入队时递归列出远端，超大目录会让“入队”等待较久。
- 系统文件选择器上传上限 64 MB（NSH 选择器把字节读进内存）；更大文件走拖拽，由 Rust 直接读本机路径。
- 未实现远端 chmod；未实现把文件从文件面板拖到终端即上传。

---

## 追加进展（传输队列补全）

### 队列持久化与生命周期

- `transfers` 表保存任务（路径、状态、进度、错误、临时数据路径、时间），应用启动时加载；`running` 状态转为 `queued` 并自动续传，`paused` 保持暂停。
- 队列最多保留 200 条已结束历史；启动时清理更旧的记录与其临时数据文件。
- 文件选择器上传的字节先写入 `数据目录/transfers/<job>.bin`，重启后仍可续传；完成 / 跳过 / 移除 / 清除后删除。
- 应用启动时 `transferList` 会触发队列泵，未完成任务自动开始。
- 移除任务或清除已结束时，本地 `.ferry-part` 立即删除；SFTP / FTP 上传的远端临时文件在后台线程尽力删除（失败不影响队列）。

### 暂停 / 继续 / 限速

- 新增 `paused` 状态与 `transferPause` / `transferResume`。运行中的任务通过 `Control` 的 pause 标志在下一个 chunk 边界停下，`.ferry-part` 保留；继续时从临时文件大小续传。
- 全局限速 `transferSetSpeedLimit(kbps)` / `transferSpeedLimit()`，存 `app_settings.transfer_speed_kbps`；限速在每次 chunk 后按全局令牌桶节流，0 表示不限速。
- 传输浮窗新增暂停 / 继续按钮与限速输入；任务卡片 key 包含状态和进度，修复了 `Each` 按 id 缓存导致进度 / 状态不刷新的问题。
- 验证：本地 5 MB 文件在 50 KB/s 下限速，UI 暂停 → 已暂停，继续 → 传输中，取消 → 已取消；数据库状态同步。

### 系统文件选择器

- 新增 `Ferry.pickUploadPaths()`：Rust 调 `nsh_core::element::pick_paths`（`files_and_folders`、多选）直接返回本地路径，文件大小不受 JS 桥限制；目录会按文件展开。
- 文件面板“上传”优先走它；Web 等无原生对话框的平台回退到 `Picker.pickFiles` 的字节路径（仍限 64 MB）。

### chmod

- 新增 `sftpChmod` / `ftpChmod` / `localChmod`：
  - SFTP：`set_metadata` 保留文件类型位后设置权限位。
  - FTP：`SITE CHMOD <octal> <path>`。
  - 本机：Unix `set_permissions`，其他平台返回不支持。
- 文件面板 `⋯` 菜单新增“权限…”，八进制输入，显示当前权限；FTP LIST 现在会解析 POSIX 权限位用于显示。
- 验证：本机 chmod 600 后列表刷新与原权限显示正确；SFTP、FTP、FTPS 端到端测试均完成 chmod 600 并在动作菜单看到“当前 600”。

### 拖到终端即上传

- 工作区左侧终端 / 编辑器区域接受文件拖放：按活动终端 OSC 7 cwd（编辑器打开时用文件所在目录）上传，重名自动改名；显示拖放高亮和结果提示。
- 空白 / 未知 cwd 时本机后端回退到用户 home，SFTP / FTP 回退到登录目录。
- 验证：headless 测试在终端区域拖入文件，文件落到 home，打开校验内容后清理。

### FTPS 端到端

- `ftp.rs` 支持 `FERRY_FTPS_CA_FILE` 追加私有 CA（rustls-pemfile），显式 FTPS 连接时使用。
- 用临时 pyftpdlib TLS 服务（自签 CA + SAN localhost/127.0.0.1）验证：FTPS 登录、目录浏览、上传、编辑器打开、下载、远端删除、本机校验全部通过。
- 限制：私有 CA 目前通过环境变量配置，尚无设置 UI；隐式 FTPS 仍未实现。

### 其他修复

- 文件列表与主机列表的 `Each` key 加入可变字段（大小、mtime、权限 / 主机名等），避免只改元数据时行内容不刷新。
- 限速与暂停的进度更新改到节流前上报，低速率下 UI 不会长时间停在 0%。

### 新增 / 变更的验证

- 永久 headless：`Transfer.test.tsx` 增加 chmod、重命名、拖到终端上传；`Download.test.tsx` 保持下载校验。
- 临时端到端：SFTP（临时 sshd，22250）、FTP（pyftpdlib，22251）、FTPS（pyftpdlib TLS，22252）均通过上传 / chmod / 下载 / 删除；验证后服务器、证书、主机与文件已清理。

---

## 追加进展（OpenSSH config / known_hosts 导入）

### 解析器

- 新增 `ssh_config.rs`：
  - `Host` 块（支持多个别名、通配/否定模式跳过）、`HostName`、`User`、`Port`、`IdentityFile`、`ProxyJump`。
  - 全局选项与 `Host *` 作为缺省值补全；多个块按别名合并。
  - `LocalForward` / `RemoteForward` / `DynamicForward` 解析为端口转发，支持 IPv4、域名与 `[IPv6]:port`。
  - `Match`、`Include`、`ProxyCommand` 给出警告并跳过。
  - `known_hosts` 解析：支持普通条目与 `[host]:port`；计算 SHA256 指纹；跳过哈希主机名（`|1|...`）、通配模式与 `@` 标记条目。
- 新增 `db::import_known_host`：按 host/port 去重，保留已有条目。
- 导入主机使用 `db::save_host`（写入 HLC，可被同步）；`ProxyJump` 在全部主机导入后按别名或 `host:port` 解析为 `jump_ids`；端口转发按 host 去重后写入。
- 主机名已存在时跳过；重复导入不会覆盖已有主机或 known_hosts。

### UI

- 顶栏新增“导入 SSH”弹窗 `SshImportDialog.tsx`：
  - 可编辑 config 与 known_hosts 路径（默认 `~/.ssh/config`、`~/.ssh/known_hosts`）
  - 可分别关闭“导入主机与转发”和“导入 known_hosts”
  - 预览主机列表、转发数、known_hosts 数、跳板/转发标记与警告
  - 导入后显示统计并刷新主机列表
- 导入过程只做快照，不写回 `~/.ssh/config`；数据库仍是唯一事实来源。

### 验证

- Rust 单元测试：
  - 全局 User、Host * IdentityFile 缺省、端口、密钥路径、LocalForward、DynamicForward、ProxyJump
  - known_hosts 普通条目、`[host]:port`、哈希条目跳过、通配条目跳过
  - IPv6 监听/目标解析
- headless UI 测试：使用 `testdata/ssh/config` 预览 3 台主机、1 个转发与跳板标记，导入后主机列表出现；测试结束时删除导入的主机。
- 手工验证：临时 config + known_hosts 导入 3 台主机，`viasrv` 的 `jump_ids` 正确指向 `jumpsrv`；LocalForward 写入 `port_forwards`；known_hosts 两条记录写入并带 SHA256 指纹。验证后数据已清理。

### 已知限制

- `Include` 支持相对路径与通配展开（最多 8 层、检测循环）；`Match` 与 `ProxyCommand` 跳过并提示。
- 哈希主机名的 known_hosts 无法还原，跳过；同一 host/port 的多个 known_hosts 密钥只保留第一条。
- `Host *` 按缺省值近似处理，复杂 OpenSSH 首值匹配语义未完全复刻。
- 私钥口令不从 config 读取；导入后若私钥有口令，首次连接时需在主机编辑中填写。

---

## 追加进展（工作区状态恢复）

- `Workspace` 通过 NSH `Storage` 按主机保存 `ferry.workspace.<hostId>`：
  - 终端 tab 数量（上限 8）、tab 标题、当前 tab、分屏的另一 pane
  - 文件侧边栏开关
  - 当前打开的编辑器文件路径
- 重新打开该主机时恢复：
  - 补建缺失的终端 tab（由用户打开主机后正常连接，启动 app 不会自动连接）
  - 恢复 tab 标题 / 当前 tab / 分屏
  - 按路径重新读取编辑器文件；文件不存在或无法读取时回退到终端并显示错误
- `FtpWorkspace` 保存 `ferry.ftp.<hostId>` 的编辑器路径并在重新打开 FTP 主机时恢复。
- 不持久化未保存的编辑器内容；离开 / 重启后未保存修改仍会丢失。
- 验证：`Workspace.test.tsx` 预置 Storage 状态，打开本机终端后恢复 2 个 tab、分屏、文件栏与编辑器内容；修改分屏 / 文件栏 / 新建 tab 后检查 Storage 写回。FTP 工作区恢复逻辑与本地工作区共用编辑器恢复路径。

---

## 追加进展（主机分组 / 标签 / 收藏 / 最近）

- `hosts` 表新增 `group_name`、`tags_json`、`favorite`、`last_used_at`（自动迁移旧库）。
- `HostView` / `HostInput` 增加分组、标签、收藏；`save_host` 未提供字段时保留原值。
- 新增 `Ferry.touch_host`（仅本地更新最近使用时间，不产生同步 HLC）与 `Ferry.set_host_favorite`（更新 HLC，参与同步）。
- 同步记录 `SyncHost` 增加 `group` / `tags` / `favorite`，带 serde 默认值兼容旧分段；`last_used_at` 不参与同步。
- 主机列表：
  - 全部 / 收藏 / 最近三种筛选
  - 分组、标签筛选 chip
  - 按分组分区显示（有分组时），未分组主机归入“未分组”
  - 行内星标收藏、分组徽标、标签文本
  - 打开主机时更新最近使用时间
- 主机表单新增分组、标签、收藏字段；表单内容可滚动，避免字段增多后底部按钮被裁掉。
- 验证：`Hosts.test.tsx` 创建带分组 / 标签 / 收藏的主机，验证分区与筛选、取消收藏后收藏筛选为空、`touchHost` 后最近筛选可见，并清理主机。`App.test` / `Import.test` 继续通过。

---

## 追加进展（加密 .ferryvault 导出 / 导入）

- 新增 `vault.rs` 与 `VaultDialog.tsx`：
  - 随机 32 字节 VaultKey 加密整份数据（主机含解密后的密码 / 口令、分组 / 标签 / 收藏、端口转发、known_hosts）。
  - Argon2id 从主口令派生 KEK，包裹 VaultKey；另生成 24 字节一次性恢复密钥（Base64URL 分组显示），用同一 salt 派生 KEK 再包裹一次。
  - 文件 JSON 只含 salt、两个包裹和密文 payload；XChaCha20-Poly1305（`XChaCha20Poly1305`）+ 域分离 AAD；Unix 下写 0600。
  - 导入先尝试主口令包裹，再尝试恢复密钥包裹；两者都失败才报“口令或恢复密钥不正确”。
  - 导入默认合并并跳过同 ID / 同路径记录；开启“覆盖同 ID 记录”时更新已有主机、转发与 known_hosts。
- UI：
  - 顶栏“保险库” → 导出 / 导入 tab
  - 导出：主口令 + 确认，系统保存对话框（或默认 Downloads/Ferry），完成后显示路径、统计和恢复密钥，可复制
  - 导入：系统文件选择器 / 手填路径，主口令或恢复密钥，覆盖开关，显示导入统计与警告
- 验证：
  - Rust 单元测试：双密钥包裹 / 解包、payload 往返、恢复密钥规范化。
  - `Vault.test.tsx`：创建带分组 / 标签 / 收藏 / 密码的主机 → 导出到临时 `.ferryvault` → 删除主机 → 用主口令导入（覆盖模式）恢复 → 再删除 → 用恢复密钥导入恢复。文件经检查为密文，权限 0600；测试后清理。
- 已知限制：
  - 只做整库导出，不支持按主机 / 分组选择性导出。
  - “覆盖”按 ID 更新记录，不删除本地独有记录。
  - 恢复密钥只在导出结果中显示一次；未保存只能靠主口令。
  - 移动端依赖默认下载目录，尚未接系统分享 / 文件选择保存。

---

## 追加进展（编辑器编码 / BOM / 换行）

- 新增 `text_file.rs`：
  - 检测 UTF-8（含 BOM）、UTF-16 LE / BE（含 BOM，或按空字节分布猜测无 BOM 的 UTF-16）、GBK。
  - 二进制检测在解码后按控制字符判断，避免把 UTF-16 误判为二进制。
  - 统计 CRLF / LF / CR，编辑时统一规范为 LF；保存时按原换行或用户选择写回。
  - 保存使用 `crate::text_file::encode`，支持 UTF-8、UTF-16 LE/BE、GBK 与 BOM；GBK 无法表示的字符会报错而不是静默替换。
- SFTP / FTP / 本机读写全部接入：
  - `FileText` 增加 `encoding` / `bom` / `lineEnding`。
  - 写接口增加 `optionsJson`（`{ encoding, bom, lineEnding }`），旧调用缺省为 UTF-8 / LF / 无 BOM。
- 编辑器 UI：
  - 标题栏显示当前编码、换行与 BOM，例如 `GBK · CRLF`、`UTF-16 LE · CRLF · BOM`。
  - 新增 `EditorEncodingDialog`，可切换 UTF-8 / UTF-16 LE / UTF-16 BE / GBK、LF / CRLF / CR、BOM；应用后标记为未保存，保存时按新选项写入。
  - SSH / 本机工作区与 FTP 工作区都支持。
- 验证：
  - Rust 单元测试：UTF-8 BOM + CRLF 往返、无 BOM UTF-16LE、GBK 中文往返、二进制拒绝。
  - `Encoding.test.tsx`：新建文件输入中文两行 → 切 GBK + CRLF 保存 → 通过 `localRead` 校验编码 / 换行 / 内容 → 重新打开显示 `GBK · CRLF` → 切 UTF-16 LE + BOM 保存 → 校验 `utf-16le` / `bom: true` / `crlf` / 内容一致。
- 已知限制：
  - 无 BOM 的 UTF-16 依靠空字节分布启发式判断；极端二进制文件可能误判（仍会尽量按控制字符拒绝）。
  - 支持 UTF-8 / UTF-16 / GBK；Shift-JIS、Latin-1 等未加入。
  - 混合换行文件按占多数的换行保存；编辑区不显示原始 CR。
  - 新文件默认 UTF-8 / LF / 无 BOM。

---

## 追加进展（SSH agent / ProxyCommand 导入）

### SSH agent

- `HostSecret.auth_method` 新增 `agent`；主机表单认证方式增加“SSH Agent”，列表徽标显示 `Agent`。
- `ssh.rs` 新增：
  - Unix / macOS：`AgentClient::connect_env()` 连接 `SSH_AUTH_SOCK`。
  - Windows：连接 `\\.\pipe\openssh-ssh-agent`。
  - 列出 agent 身份并逐个用 `authenticate_publickey_with` 尝试；支持 RSA 的 SHA-2 协商。
  - agent 无身份、无法连接或无匹配身份时给出明确错误。
- 终端、SFTP、跳板机、端口转发都复用 `connect_authenticated`，因此都支持 agent。
- 验证：临时 `ssh-agent` + `ssh-add` + 临时 sshd（仅公钥），主机选择“SSH Agent”后终端显示“已连接”，SFTP 文件面板正常读取远端 home；验证后 agent、sshd、密钥与主机已清理。

### ProxyCommand 导入

- 解析 `ProxyCommand`：
  - `ssh -W %h:%p jump`（含 `-l` / `-p`）转换为 `ProxyJump` 跳板机。
  - `nc` / `netcat` / `ncat` / `connect` / `socat` 且含 `%h` `%p` 视为直连，不导入代理命令。
  - 其他命令提示“不支持，已忽略”，不执行任意 shell 命令。
- 主机表单 / 主机列表支持 `agent` 认证方式。
- 验证：Rust 单元测试覆盖 `IdentityAgent`、`ProxyCommand ssh -W`、`nc` 直连形式；现有 OpenSSH 导入 UI 测试继续通过。

### 已知限制

- Windows 只连接 OpenSSH agent named pipe，未接 Pageant。
- 任意 `ProxyCommand` 不执行，只识别常见跳板 / 直连形式。
- agent 身份选择目前按 agent 返回顺序逐个尝试，没有“指定身份”UI。

---

## 追加进展（同步自动触发 / 增量推送 / 快照压缩）

- `sync_config` 新增 `last_push_hlc`；`SegmentEnvelope` 增加可选 `full` 标记（旧分段兼容）。
- 推送逻辑：
  - 普通推送只导出 `hlc > last_push_hlc` 的主机、转发与 known_hosts；首次同步、或每 20 次推送写一次全量快照。
  - 导出前给缺少 HLC 的旧记录补一个 HLC，保证只推送一次。
  - 推送成功后更新 `last_push_hlc`；没有变更时不写分段，只更新最后同步时间。
  - 全量快照推送成功后，后台尽力删除本设备更旧的分段（按 `op-<seq>` 文件名），保留快照与之后的分段。
- 自动触发：
  - 新增 `Ferry.syncPending()` 检查本地是否有未推送变更。
  - 主机列表每 6 秒检查一次；有变更且已配置同步时自动调用 `syncNow`，完成后刷新主机列表。
  - `syncNow` 加进程内互斥锁，避免自动同步与手动同步并发写同一设备序列。
- 验证（临时 mock WebDAV 服务，支持 PROPFIND/MKCOL/PUT/GET/DELETE）：
  - 创建保险库 → 新建主机后 `syncPending` 为 true；手动同步 `changed=1, full=false`，之后 pending 为 false。
  - 切换收藏后再次同步 `changed=1`；新建第二台主机后不手动同步，约 6 秒内自动同步完成。
  - 将 `local_seq` 置为 19 后创建变更再同步：第 20 次推送为 `full=true`，远端本设备目录只剩全量快照分段，旧分段被清理。
- 已知限制：
  - 自动同步仅在 app 运行时生效；app 关闭期间的远端变更要等下次启动 / 手动同步。
  - 全量快照删除旧分段依赖“其他设备会拉取该快照”的假设；长期离线且 cursor 恰好越过的极端情况未做专门处理。
  - 仍未对真实 Nextcloud / ownCloud / 坚果云、Digest 认证、自签名证书、重定向做验证。

---

## 追加进展（终端体验 / WebDAV 兼容）

### Ghostty 终端

- OSC 52：`Ghost::feed` 收集 `ClipboardWrite` 事件，通过现有 `Copy` 事件交给 TSX 写入系统剪贴板；只接受 `text/*` 内容，空内容忽略。新增 Rust 单元测试 `osc52_writes_clipboard`。
- 分屏可拖拽：`Workspace` 增加 `splitRatio`，用 `PanResponder` 拖动分隔条，限制在 20%–80%；两个 pane 按比例 flex；比例写入工作区 Storage 并在恢复时还原。`Workspace.test` 验证拖动后 Storage 比例变化。
- 拖动分隔条新增 `split-divider` 测试 ID；终端组件新增 `paneFlex` 属性。

### WebDAV 兼容

- `WebDav::new` 设置 `RedirectAuthHeaders::SameHost`，同主机重定向时保留 Basic Authorization。
- `FERRY_WEBDAV_INSECURE=1` 时关闭 TLS 证书校验（仅用于自签名测试/临时环境，默认关闭）。
- 仍未实现 Digest 认证；真实 Nextcloud / 坚果云等仍需后续验证。

### 验证

- `nsh check` 通过；`nsh test` 25 个测试（15 Rust + 10 TSX）全部通过。

---

## 追加进展（隐式 FTPS）

- `hosts.protocol` 新增 `ftpsi`；主机表单增加“FTPS（隐式）”，默认端口 990；FTP 工作区路径与是否密钥认证判断同步支持。
- `ftp::connect` 在 `ftpsi` 下使用 `RustlsFtpStream::connect_secure_implicit`，启用 suppaftp `deprecated` feature；仍支持 `FERRY_FTPS_CA_FILE` 追加 CA。
- 限制：尚未用隐式 FTPS 服务端做端到端验证（pyftpdlib 无隐式模式）；代码路径复用显式 FTPS 的登录 / 传输 / 目录操作。

---

## 追加进展（WebDAV Digest / 手机窄屏）

### WebDAV Digest

- `WebDav::send` 在收到 `401 + WWW-Authenticate: Digest` 后计算并重试一次：
  - 支持 MD5 / MD5-sess / SHA-256 / SHA-256-sess（qop=auth，也兼容无 qop）
  - 解析 realm / nonce / opaque / algorithm / qop，使用递增 nc 与随机 cnonce
  - Basic 仍作为初始预认证；重定向同主机保留认证头
- 验证：
  - Rust 单元测试覆盖 RFC 2617 的 MOVE/GET 响应向量与 challenge 解析。
  - 临时 Python WebDAV 服务强制 Digest（MD5, qop=auth），`webdavProbe` 完成 PROPFIND / MKCOL / PUT / GET / MOVE / DELETE 并清理成功。
- 仍未对真实 Nextcloud / 坚果云等做兼容验证；未实现 Digest auth-int。

### 手机窄屏

- `windowSize().width < 700` 时进入紧凑模式：
  - 主机列表：顶栏与搜索换行，按钮自动换行，内边距缩小。
  - SSH / 本机工作区：文件侧边栏作为全屏抽屉覆盖终端；默认关闭，打开文件后自动收起；隐藏分屏按钮；分屏比例逻辑不启用。
  - FTP 工作区：默认显示编辑器，顶栏“文件 / 编辑”切换全宽文件面板；编辑器保持挂载，避免切换时丢失状态。
- 新增 `Mobile.test.tsx`：390×844 下打开本机终端，验证分屏入口隐藏、文件面板默认隐藏、打开后宽度大于 300、再次关闭。
- 仍未做 iOS / Android 真机、软键盘细节与商店构建验证。

---

## 追加进展（终端平滑滚动）

- `ViewState` 新增 `scroll_shift` 与滚动动画代数：
  - 滚轮 / PageUp / PageDown 仍立即切换 Ghostty viewport。
  - 同时把新内容初始偏移 `-delta * line_height`（最多 6 行），用 8 步约 96ms 的 ease-out 动画滑回 0；行 canvas 与光标都读取该偏移。
  - 新滚动会递增代数，旧动画自动退出；resize / reset 立即清零。
- 视觉验证有限：逻辑已编译并通过 Rust 测试；尚未做真实窗口 FPS / 手感回归。

---

## 追加进展（SFTP 连接复用）

- `sftp.rs` 新增按 host id 的连接池：
  - 每个 host 缓存 `SshConnection + Arc<SftpSession>`，文件面板的 list / read / write / mkdir / rename / delete / chmod 共用一条连接。
  - 每次调用先比较当前 `HostSecret`（地址、端口、用户、认证方式、密码、密钥、口令）；变化时自动重连。
  - 任一操作失败时清空缓存，下次操作重建。
  - `Ferry.saveHost` / `deleteHost` 主动失效对应缓存。
- 传输队列的 `sftp_xfer` 仍使用独立连接（大文件传输不阻塞文件面板操作）。
- 验证：临时 sshd 上连续执行 list / mkdir / write / read / 覆盖写 / rename / list / delete，全部复用同一缓存连接完成；测试后清理主机、known_hosts、远端目录与 sshd。
- 限制：终端会话之间仍各自建立 SSH 连接；真正的多路复用（一个连接承载多个 PTY / SFTP / 隧道）尚未实现。

---

## 追加进展（iOS 模拟器 / 安全区）

- `nsh package --target ios-simulator` 成功构建 `Ferry.app`（aarch64-apple-ios-sim，约 42 MB），安装到已启动的 iPhone 18 Pro 模拟器并启动。
- 截图验证：
  - 主机列表、筛选、空状态正常显示。
  - iOS 状态栏 / 刘海安全区已通过 `safeArea()` 加在顶栏与页面底部。
  - 手机上隐藏“本机终端”入口（桌面 PTY 不可用）和底部 Phase 0 提示，避免被 Home 指示条裁切。
- 仍未验证：iOS 真机、软键盘输入、后台 SSH 断连策略、App Store 签名与上传。
- 平台构建记录：
  - iOS 模拟器：成功（`Ferry.app`，aarch64-apple-ios-sim）。
  - Linux：成功（runner 目录 + `Ferry.tar.gz`，未在 Linux 主机运行）。
  - Windows：交叉编译链（cargo-xwin / MSVC target / llvm-ar / NASM）已装好，但 `ghostty-vt-sys` 的 Zig 交叉编译缺少 MSVC SDK 的 C/C++ 头文件，构建失败；需 Windows 主机或 MSVC SDK 环境。
  - Android：SDK/NDK 已找到，但 `ghostty-vt-sys` 没有 `aarch64-linux-android` Zig target，构建被阻塞；需要 Android 终端 fallback 或上游支持。

---

## 追加进展（多 Pane 分屏）

- `Workspace` 从固定 active + splitWith 改为 `panes: string[]` + `paneRatios: number[]`，最多 4 个 pane：
  - “+ 分屏”新增 pane；“单栏”折叠回当前活动 pane。
  - 每个分隔条独立 `PaneDivider` PanResponder，拖动时保持相邻两个 pane 比例和不变，最小 15%。
  - tab 点击：已在 pane 中则切换活动；不在 pane 中则恢复为单栏显示该会话。
  - 关闭 pane 时移除并归一化剩余比例；活动 pane 被关闭时选择相邻 pane。
  - 工作区持久化 `panes` / `paneRatios`，兼容旧 `splitWith` / `splitRatio` 状态。
- `Workspace.test.tsx` 更新旧分屏恢复与拖拽测试，新增 4 pane 添加 / 折叠测试；`Mobile.test.tsx` 验证手机宽屏不显示“+ 分屏”。
- 仍限制为横向分屏；没有纵向 / 网格布局。

---

## 追加进展（终端会话共享 SSH 连接）

- `SshSession::connect` 改为通过按 host id 的共享 broker：
  - broker 线程持有 `SshConnection`，为每个终端会话打开独立 PTY channel（`channel_open_session` + PTY + shell），输出仍经每个会话的 `OutEvent` pump 送到对应终端。
  - 首会话认证时把该会话的 `evt_tx` 传给 `connect_authenticated`，2FA 提示仍能到 UI；后续会话复用已认证连接。
  - 主机配置（地址/端口/用户/认证/密码/密钥/口令/跳板机）变化时自动重建连接；保存/删除主机会失效 broker。
  - 连接打开 channel 失败时清除缓存并重试一次。
- 验证：临时 sshd 上打开主机终端（连接 A + SFTP 连接 B），再新建终端 tab；sshd 日志显示两个 `shell on ttys017/ttys018` 共用同一个客户端端口 57696，`Accepted publickey` 总数保持 2（终端 broker + SFTP），没有第三个认证。
- 限制：终端 broker 与 SFTP pool 仍各用一条 SSH 连接；端口转发每任务独立；broker 连接在最后一个终端关闭后不会主动断开。
