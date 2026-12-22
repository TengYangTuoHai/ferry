# 2026-12-22 夜间自主工作记录

本次会话在 `main` 工作树上完成了 10 组改动。没有提交 commit，也没有执行不可逆操作（没有删除用户数据、没有改写远端仓库、没有发布）。全部改动均可通过 `git diff` 审查。

## 验证结果

```sh
nsh check                         # 通过（Rust + TSX）
FERRY_DATA_DIR=$(mktemp -d) nsh test
# 47 tests: 47 passed, 0 failed
```

新增的自动化测试：

- `EditorDirty.test.tsx` — 未保存修改保护、从工作区返回前确认
- `EditorError.test.tsx` — 文件侧边栏关闭时仍显示打开失败
- `FilePanel.test.tsx` — 目录筛选、路径分隔符名称校验
- `HostForm.test.tsx` — 密码必填、端口格式、跳板机限制与防环
- `KnownHosts.test.tsx` — 指纹列表与删除
- Rust 单测：`crypto`、`db`、`local_fs`、`transfers`、`ssh`、`sync`

---

## 1. 编辑器未保存保护补全

**问题**：点击当前已经打开的文件会重新读取并静默丢弃未保存修改；从工作区点“← 主机”直接退出，编辑器修改丢失；FTP 工作区关闭编辑器和返回主机也不确认。

**改动**：

- `src/Workspace.tsx`：同路径文件只切回编辑器 tab，不重新加载；`back()` 在脏状态下弹出放弃修改确认；确认“返回”后才退出。
- `src/FtpWorkspace.tsx`：同样修复同文件点击、`ftp-back`、关闭编辑器；统一三种放弃场景（打开另一个文件 / 关闭 / 返回）。
- 新增 `EditorDirty.test.tsx` 覆盖“同文件保留 + 取消返回 + 确认返回 + 清理”。

## 2. 文件面板筛选与名称校验

**问题**：大目录只能滚动查找；新建 / 重命名允许输入 `../x` 或带路径分隔符的名称，可能误写到当前目录之外。

**改动**：

- `src/FilePanel.tsx`：新增“筛选当前目录…”输入框（`file-search`），目录切换时自动清空；无匹配时显示提示。
- 新增 `invalidEntryName()`，新建目录、新建文件、重命名都会拒绝 `.`、`..`、含 `/` 或 `\` 以及 NUL 的名称。
- 加载失败后允许 cwd 再次触发重试（不再永久跳过该路径）。
- 新增 `FilePanel.test.tsx`。

## 3. 已信任主机指纹管理器

**问题**：known_hosts 只能通过首次连接写入，用户无法查看或删除，也就无法在服务器重装后主动重置 TOFU。

**改动**：

- `ext/ferry-native/src/db.rs`：新增 `KnownHostView`、`list_known_hosts`、`delete_known_host`，并补充数据库单测。
- `ext/ferry-native/src/lib.rs`：暴露 `listKnownHosts()`、`deleteKnownHost()`；同时补充 `getSetting` / `setSetting`（供后续设置 UI 使用）。
- 新增 `src/KnownHostsDialog.tsx`：顶栏“主机指纹”打开，展示主机、端口、密钥类型、SHA-256 指纹、记录时间；删除需二次点击。
- 新增 `KnownHosts.test.tsx`（用 `testdata/ssh/known_hosts` 播种，删除后清理）。

## 4. 文件替换安全性

**问题**：本地 / SFTP / FTP 的重命名在第一次失败后会先删除目标再重试；编辑器保存也会先删原文件，第二次失败会导致原文件和新内容全部丢失。传输完成时同样会先删目标。另外保存会丢失原文件权限。

**改动**：

- `local_fs.rs`：新增 `replace_local()`，先尝试直接 rename；只有源和目标都存在时才把旧目标移到 `.ferry-bak-*`，替换成功后删除备份，失败则恢复备份。编辑器保存会继承原文件权限，写临时文件失败会清理临时文件。
- `sftp.rs`：新增 `replace_remote()`，同样的备份/恢复策略；保存时保留原权限，并检查 `flush` / `shutdown` 错误。
- `ftp.rs`：新增同样的 `replace_remote()`。
- `local_xfer.rs`、`sftp_xfer.rs`、`ftp_xfer.rs`：统一改用上述安全替换，不再先删目标。
- 单测覆盖：缺失源不会删除目标、正常覆盖、权限保留、无临时残留。

## 5. 本机凭据密钥加固

**问题**：`local.key` 不是 32 字节时会被静默重新生成，导致所有已保存密码、私钥口令、同步密码和 VaultKey 永久无法解密；创建时还存在先写文件后 chmod 的窗口和并发竞争。

**改动**：

- `crypto.rs`：`create_new` + Unix `mode(0600)` 原子创建；进程内串行化首次创建；文件已存在但长度不对时**报错而不覆盖**；读取时若权限过宽会收紧到 0600。
- 抽出 `local_key_at` / `seal_with` / `open_with`，便于不依赖真实数据目录做单测。
- 新增 3 个单测：复用同一密钥、损坏密钥 fail closed 且不改文件、加解密往返与篡改检测。

## 6. 下载路径穿越与本地目录 symlink 循环

**问题**：恶意 / 异常 SFTP/FTP 服务器可以返回名为 `../x` 的条目，下载目录展开时会写到用户选择目录之外；本地上传目录展开跟随 symlink，可能递归成环或复制目录树外文件。

**改动**：

- `transfers.rs`：新增 `safe_rel_path()`，拒绝绝对路径、空段、`.`、`..`、内部 `\`、NUL，以及 Windows 保留名 / 结尾空格点；下载目录展开时逐条校验。
- `walk_local`：改用 `entry.file_type()`，跳过所有 symlink，并增加 64 层深度上限。
- 新增单测：危险相对路径全部拒绝；symlink 循环与外部 symlink 不会被展开。

## 7. 会话生命周期与 SSH 信任边界

**问题**：重连时旧 session 未被关闭，旧回调也没有 `seq` 防护，会把旧输出混进新终端；跳板机沿用目标主机的 `once`/`update` 信任决定，可能在用户只确认目标指纹时静默接受跳板机指纹变化。

**改动**：

- `src/TerminalSession.tsx`：连接前关闭旧 session；`onData` / `onCwd` / `onTitle` 都检查 `connectSeq`；已连接时隐藏“重新连接”按钮。
- `ext/ferry-native/src/ssh.rs`：新增 `hop_trust()`，只有最后一跳继承用户的 TOFU 决定，跳板机始终 `strict`；跳板机指纹变化需要通过“主机指纹”管理器显式删除后重新 TOFU。
- 新增 `ssh::tests::only_the_final_hop_inherits_trust`。

## 8. 编辑器打开竞态与错误可见性

**问题**：连续打开两个文件时，慢的旧读取可能覆盖新文件状态；打开失败只在文件侧边栏显示，而移动端打开文件后侧边栏会立即收起，用户看不到失败原因。

**改动**：

- `src/Workspace.tsx`、`src/FtpWorkspace.tsx`：为 `doOpen` 增加请求序号，过期响应直接丢弃；loading 状态只由最后一次请求结束。
- `src/Workspace.tsx`：新增工作区级 `editor-error` 横幅（带“关闭提示”），不再依赖侧边栏是否打开；移除侧边栏内的重复错误块。
- 新增 `EditorError.test.tsx`：侧边栏关闭时恢复一个不存在的编辑器路径，仍能看到错误。

## 9. 主机表单校验

**问题**：编辑没有已保存密码的主机时可以不填密码直接保存；端口 `22abc` 会被 `parseInt` 接受为 22；跳板机选择器允许 FTP 主机和 A↔B 循环。

**改动**：

- `src/HostForm.tsx`：密码认证且没有已保存密码时强制填写；端口必须匹配 `^\d+$`。
- 跳板机候选仍会显示非 SSH 主机，但点击不会加入，并标注“仅 SSH 主机可作跳板”；保存时过滤失效 / 非 SSH 跳板 id，并沿跳板链检测环，返回“跳板机链不能形成循环”。
- 新增 `HostForm.test.tsx` 覆盖全部三种情况并清理测试主机。

## 10. 同步稳健性

**问题**：HLC 时钟启动时从 0 开始，系统时钟回拨或重启后新修改可能小于 `last_push_hlc` 而永远不会推送；同步导出 / 保险库导出在密码解密失败时静默写成 `None`，会把凭据丢失传播到其他设备；自动同步的并发保护在第一个 `await` 之后才置位，可能重复进入。

**改动**：

- `sync.rs`：`load_config` 时用 `last_push_hlc` 与三张表的最大 HLC 调 `observe_hlc()`，保证后续 HLC 单调。
- `sync.rs` / `vault.rs`：密码 / 私钥口令解密失败时中止导出并返回明确错误，不再静默丢弃。
- `App.tsx`：`autoSyncing` 在第一次 `await` 之前置位。
- 新增 `sync::tests::hlc_is_monotonic_and_tracks_seen_stamps`。

---

## 额外整理（不计入十项）

- 接受主机指纹更新（TOFU `update`）时现在会写入新的 HLC，使密钥轮换能参与同步，而不是被其他设备上的旧记录覆盖。
- `scripts/verify.sh` 默认创建临时 `FERRY_DATA_DIR` 并在退出时清理；CI 的 `nsh test` 也使用 `runner.temp` 下的数据目录，避免测试污染真实主机库。
- `Vault.test.tsx` 改用唯一临时路径并在结束时删除；`README.md` 补充新功能与测试隔离说明；`docs/design.md` 顶部注明该文档为设计初稿、实现以 README / phase0-report / 源码为准。

## 仍然值得后续处理（本次未做）

按重要度排列，均来自代码审计，未在本次改动范围内：

1. `known_hosts` 仍以 `(host, port)` 为主键，服务器同时提供多种密钥类型时可能误报指纹变化（需要迁移到 `(host, port, key_type)`，并同步修改 sync 数据格式）。
2. 传输续传只按临时文件大小判断，源文件在暂停期间变化时可能把旧的部分内容当成完整文件（应记录源 size/mtime 或 hash）。
3. 端口转发删除仍是一次点击；编辑正在运行的转发不会停止 / 重启旧隧道。
4. 多数弹窗仍是固定像素宽度，390px 手机屏会溢出。
5. 键盘交互认证（2FA）目前只用于终端连接；SFTP / FTP 独立连接时没有提示通道。认证提示的 300 秒超时也不会主动关闭 UI。
6. FTPS 私有 CA 目前仍只有 `FERRY_FTPS_CA_FILE` 环境变量，没有 UI；系统 Keychain / Keystore 仍是 Phase 0 占位。
7. 文档中仍有与实现不一致的历史段落（`docs/ghostty-spike.md`、`docs/phase0-report.md` 的早期限制说明）。
