# Ferry

跨平台 SSH 与文件传输工作台。UI 用 [NSH](https://nsh.dev) + TSX，SSH / SFTP / 存储 / 加密用 Rust `nshm`（`ferry-native`）。设计文档见 [docs/design.md](docs/design.md)。

## 下载

- **macOS arm64 v0.1.0**：[Ferry-0.1.0-macos-arm64.zip](https://github.com/TengYangTuoHai/ferry/releases/download/v0.1.0/Ferry-0.1.0-macos-arm64.zip)
  - 当前为 ad-hoc 签名、未公证；首次打开请右键 `Ferry.app` → 打开，或到“系统设置 → 隐私与安全性”允许。

## 当前进度（Phase 0）

已跑通的可运行片段：

- 主机列表（第一屏）、搜索、新建 / 编辑 / 删除主机
- **手机窄屏布局**：主机列表顶栏 / 搜索自动换行；SSH 工作区的文件面板变为全屏抽屉，打开文件后自动收起；FTP 工作区在“文件 / 编辑”之间切换；手机宽度隐藏分屏入口和本机终端入口；iOS 安全区已适配。iOS 模拟器包已构建并在 iPhone 模拟器启动验证
- **工作区恢复**：按主机保存终端 tab 数量 / 标题 / 当前 tab / 分屏 / 文件栏开关 / 打开的编辑器文件；重新打开该主机时恢复。应用启动仍先显示主机列表，不自动连接；未保存的编辑内容不持久化
- **编辑器编码与换行**：自动识别 UTF-8 / UTF-16 LE / BE / GBK、BOM 与 LF / CRLF / CR；编辑区统一按 LF 编辑，保存时恢复原编码、BOM 与换行符。编辑器标题栏显示当前编码，可手动切换编码 / 换行 / BOM
- **加密保险库导出 / 导入**：顶栏“保险库”可把主机、凭据、分组 / 标签 / 收藏、端口转发和 known_hosts 导出为 `.ferryvault`；文件用 Argon2id 派生密钥 + XChaCha20-Poly1305 加密，主口令与一次性恢复密钥都能解锁。导入可选合并或覆盖同 ID 记录
- **主机分组 / 标签 / 收藏 / 最近**：主机可设置分组与多个标签；列表按分组分区显示，可按分组、标签、收藏筛选，也可只看最近连接；每行星标可直接收藏 / 取消收藏，新建 / 编辑弹窗可填写分组、标签与收藏状态
- **OpenSSH 导入**：顶栏“导入 SSH”预览并导入 `~/.ssh/config` 的 Host / HostName / User / Port / IdentityFile / IdentityAgent / ProxyJump / LocalForward / RemoteForward / DynamicForward，以及 `known_hosts`；重复主机 / 转发会跳过。`Include`（含通配）会展开；常见的 `ProxyCommand ssh -W %h:%p jump` 会转换为跳板机，`nc` / `connect` / `socat` 直连形式会识别，其余 `ProxyCommand`、`Match` 与哈希 / 通配 known_hosts 条目会给出提示并跳过
- **主机指纹管理器**：顶栏“主机指纹”列出已信任的 known_hosts 记录（主机、端口、密钥类型、SHA-256 指纹与记录时间），可删除单条记录让下次连接重新 TOFU；删除仅影响本机记录
- **文件面板筛选与名称校验**：当前目录可按名称实时筛选；新建文件 / 目录与重命名会拒绝 `.`、`..` 以及包含 `/` 或 `\` 的名称，避免误写到当前目录之外
- **编辑器未保存保护**：点击当前已打开的文件不会重新加载并丢弃修改；关闭编辑器、返回主机列表或切换文件前都会确认放弃修改；打开失败的错误在当前工作区顶部始终可见
- 主机配置存本机 SQLite；密码、私钥口令用本机密钥加密保存（Phase 0 是 0600 密钥文件，后续换 OS Keychain / Keystore）
- SSH 终端：密码、私钥（含私钥口令）、SSH agent、keyboard-interactive（2FA / OTP 弹窗逐项应答）认证，PTY、输入、窗口尺寸变化、OSC 7 当前目录、OSC 0/2 标题
- **Ghostty 终端视图（Spike）**：终端已从 `nsh/base Terminal` 切换为自定义 Rust 组件 `FerryTerminal`，底层用 `libghostty-vt`（`ghostty-vt = "=0.9.0"`）+ NSH canvas 自绘；支持颜色/光标（含闪烁）、平滑滚动回看（滚轮、Shift+PageUp/Down）、选区复制与 OSC 52 程序写剪贴板（onCopy → 剪贴板）、括号粘贴、程序鼠标上报、IME 组合态浮层、终端内查找（高亮与自动定位）、Ctrl/Cmd+点击打开链接（明文 URL 与 OSC 8）；终端输出由 Rust 会话直连 emulator（不经过 TSX）；每行独立 canvas（行槽位按需动态增长、不设 256 上限），基于 Ghostty dirty rows 只重绘变化的行；搜索激活时仅高亮范围变化才全量刷新；相邻背景/ASCII 文本 run 合并绘制；完整记录与限制见 [docs/ghostty-spike.md](docs/ghostty-spike.md)
- 主机指纹 TOFU：首次连接记录；变化时阻断，弹窗展示旧/新 SHA-256 指纹，可选“仅本次继续 / 更新并继续 / 取消”
- **跳板机**：主机可配置有序跳板机链（最多 8 跳），连接 SSH 终端与 SFTP 时逐跳经 `direct-tcpip` 建立隧道；跳板机选择在新建 / 编辑主机弹窗中完成，主机列表显示“跳板 N”标记
- **FTP / FTPS**：主机协议可选 SSH / FTP / FTPS（显式 TLS）/ FTPS（隐式 TLS，默认端口 990）；FTP / FTPS 主机打开独立的文件工作区（无终端），支持目录浏览、上传下载、拖拽、新建 / 重命名 / 删除 / chmod、文件编辑保存与冲突检测；使用密码登录。显式 FTPS 已用临时 TLS FTP 服务端到端验证；隐式 FTPS 已实现但尚未端到端验证；私有 CA 可通过 `FERRY_FTPS_CA_FILE=/path/ca.pem` 追加信任
- **WebDAV 同步（端到端加密）**：顶栏“同步”可创建或加入个人保险库；主机、凭据、跳板机、端口转发与 known_hosts 经 Argon2id + XChaCha20-Poly1305 加密后以不可变分段同步到 WebDAV。本地变更后约 6 秒自动同步（也可手动“立即同步”）；每次只推送 HLC 晚于上次推送的记录，每 20 次推送写一次全量快照并清理本设备更旧分段；WebDAV 重定向保留同主机 Basic 认证，自签名证书可用 `FERRY_WEBDAV_INSECURE=1` 临时放行
- **端口转发**：主机工作区“转发”弹窗配置并启停本地转发 (`-L`)、远程转发 (`-R`) 与动态 SOCKS5 代理 (`-D`)；独立 SSH 连接并支持跳板机链路；离开弹窗后继续运行，应用退出时结束
- **多会话与分屏**：同一主机可开多个终端会话 tab（新建 / 关闭），同一主机的终端 tab 共享一条 SSH 连接（不同 PTY channel）；支持最多 4 个 pane 的横向分屏，任意分隔条可拖拽调整比例，点击 pane 切换活动 pane
- 右侧 SFTP 文件侧边栏：目录浏览、上级、刷新、新建目录 / 新建文件，跟随活动终端的当前目录；同一主机复用一条 SFTP 连接（主机配置变更时自动失效）
- **上传 / 下载与传输队列**：文件侧边栏支持“上传”按钮（Rust 调系统文件选择器，直接拿路径，不经过 JS 内存、无 64 MB 限制）、拖入文件或整个目录、在终端区域拖入即上传到当前 cwd、单文件 / 目录下载、重命名、删除、修改权限（chmod）；上传默认重名自动改名，下载由系统保存对话框选择位置。所有传输进入 Rust 侧统一队列（单文件任务，目录自动展开），支持进度、暂停 / 继续、取消、失败重试、临时文件续传与目标冲突处理（覆盖 / 跳过 / 重命名）；队列持久化到 SQLite，应用重启后未完成任务自动继续（暂停的保持暂停）；全局浮窗可查看全部任务、设置 KB/s 限速、清除已完成
- 内置编辑器：打开远端 UTF-8 文本 / 代码文件，编辑后经临时文件 + rename 保存，带 mtime/size 冲突检测；重命名 / 删除当前打开文件时编辑器路径会同步更新或关闭
- 未保存修改、保存冲突的确认弹窗
- **本机终端**：主机列表顶部内置入口，桌面端通过 `portable-pty` 启动本机 shell；右侧为本机文件侧边栏，同样支持编辑器打开与保存（移动端会返回不支持提示）
- **WebDAV 兼容性测试**：顶栏“WebDAV 测试”弹窗，验证 Basic 认证与 PROPFIND / MKCOL / PUT / GET / MOVE / DELETE，并清理测试目录；仅验证传输，不做同步

尚未实现（已排期）：超大目录入队时的后台展开、FTPS 私有 CA 的 UI 配置、任意 ProxyCommand 执行、真实 Nextcloud / 坚果云验证、系统 Keychain、移动端真机与商店构建。

Phase 0 验证记录见 [docs/phase0-report.md](docs/phase0-report.md)。2026-12-22 夜间改动记录见 [docs/overnight-2026-12-22.md](docs/overnight-2026-12-22.md)。

## 目录

```text
App.tsx                 应用入口（Window + 主机列表）
src/
  model.ts              类型与路径 / 语言辅助
  theme.ts              颜色与基础样式
  HostForm.tsx          新建 / 编辑主机弹窗
  FilePanel.tsx         SSH / 本机 / FTP 共用的文件面板（上传、下载、拖拽、重命名、删除）
  SshImportDialog.tsx   OpenSSH config / known_hosts 导入预览与执行
  VaultDialog.tsx       加密 .ferryvault 导出 / 导入
  EditorEncodingDialog.tsx  编辑器保存编码 / 换行 / BOM 选择
  TransferDock.tsx      全局传输队列浮窗（进度、取消、重试、清除）
  Workspace.tsx         终端、编辑器、文件侧边栏、各类确认弹窗
ext/ferry-native/       Rust nshm
  src/lib.rs             导出给 TSX 的 Ferry 模块与 SshSession
  src/db.rs              SQLite hosts / known_hosts
  src/crypto.rs          本地凭据加解密（Phase 0 占位）
  src/ssh.rs             russh 连接 / 会话事件 / 终端桥接 / OSC 解析
  src/terminal_ui.rs     FerryTerminal：libghostty-vt + NSH canvas 终端组件
  src/ssh_config.rs      OpenSSH config / known_hosts 解析与导入
  src/vault.rs           加密 .ferryvault 导出 / 导入
  src/text_file.rs       文本编码 / BOM / 换行检测与转换
  src/sftp.rs            SFTP 列表 / 读 / 写 / 建目录 / 删除 / 重命名
  src/sftp_xfer.rs       SFTP 上传 / 下载 / 目录展开（传输队列后端）
  src/ftp_xfer.rs        FTP / FTPS 上传 / 下载 / 目录展开
  src/local_xfer.rs      本机文件复制（传输队列后端）
  src/transfers.rs       传输任务、并发、进度、取消、重试与目标冲突
  src/local.rs           本机 PTY 终端（桌面端）
  src/local_fs.rs        本机文件列表 / 读 / 写 / 建目录 / 删除 / 重命名
  src/webdav.rs          WebDAV 最小客户端与连通性探测
docs/                   设计文档与 Phase 0 报告
```

## 运行

```sh
nsh run                    # 本机原生窗口（macOS 为 AppKit）
nsh check                  # Rust cargo check + TSX 类型检查
nsh test                   # Rust 测试 + headless TSX 测试
nsh test --target macos    # 在真实 AppKit 宿主上跑测试（可选）
scripts/verify.sh          # check + test，使用临时 FERRY_DATA_DIR，不读写真实主机数据
```

测试会使用 `FERRY_DATA_DIR` 指向的数据目录；未设置时会回退到真实应用数据目录。可用 `scripts/verify.sh` 自动使用临时目录，或直接运行 `nsh test` 前手动设置 `FERRY_DATA_DIR`，避免测试期间的主机记录进入日常数据库。

首次进入是空主机列表。点“新建主机”，填写地址、端口、用户名与密码或私钥路径；保存后点“打开终端”。

## 依赖版本说明

`nsh 0.10.1` 的移动端 / 描述构建会把 `nsh-js`（quickjs-jit-stdlib）一起解析，它要求 `rsa 0.10.0-rc.19` 的 `sha2` feature，与最新 `russh` 使用的 `rsa 0.10` 稳定版冲突；同时 `russh-sftp 4.x` 的 wasm 依赖会拉高 `wasm-bindgen`。因此当前固定：

- `russh = "0.54"`（实际解析 0.54.5，使用 `rsa 0.9`）
- `russh-sftp = "2.4"`
- 本机 PTY 仅在桌面目标引入 `portable-pty = "0.9"`；WebDAV 使用 `ureq = "3.5"`（需开启 `allow_non_standard_methods` 才能发 PROPFIND 等方法）
- Ghostty 终端引擎使用 `ghostty-vt = "=0.9.0"`（libghostty-vt 1.0.1，`default-features = false`）；macOS 首次构建会自动下载预编译静态库。Linux / Android 需要 Zig 0.17，Windows MSVC 需参考 `docs/ghostty-spike.md` 配置

升级 nsh 或 russh 前先跑 `nsh check` 确认依赖能一起解析。
