# Ghostty 终端迁移 Spike

日期：2026-12-22
状态：最小可用 Spike 已跑通（桌面 macOS），后续已持续迭代

> **说明**：本文保留了 Spike 阶段的原始记录。以下早期限制已在后续提交中解除，当前状态请以 [README.md](../README.md) 与源码为准：
> - 分屏已升级为最多 4 pane、可拖拽调整比例，且同一主机的终端 tab 共享一条 SSH 连接
> - 行 canvas 槽位已改为按需动态增长（不再有 256 行上限）
> - 搜索激活期间仅在高亮范围变化时全量刷新；相邻背景/ASCII 文本 run 已合并绘制
> - 已支持 OSC 52 剪贴板写入（`onCopy` → 系统剪贴板）

## 目标

把 Ferry 的终端视图从 `nsh/base Terminal`（NSH 自带 vte 模拟器）切换为 **Ghostty 引擎 `libghostty-vt`**，参考 Nex 的做法：用自定义 Rust nshm 组件 + NSH canvas 自己绘制终端，不再依赖 NSH `Terminal` 组件。

## 依赖

```toml
ghostty-vt = { version = "=0.9.0", default-features = false }
nsh-base = { version = "0.10.1", default-features = false }  # 隐藏原生 input 用
```

- `ghostty-vt 0.9.0` 对应 `libghostty-vt vt-1.0.1`（crate 版本元数据 `0.9.0+ghostty-vt.1.0.1`）。
- `ghostty-vt-sys` 在 macOS 首次构建时自动下载官方预编译静态库并链接（需要网络）。`default-features = false` 关掉了 Kitty graphics 特性。
- 其它平台构建要求（来自 crate README）：
  - macOS / iOS / Windows GNU 有预编译库
  - Linux / Android 需要用 Zig 0.17 从源码构建（`build.zig`）
  - Windows MSVC 若用预编译库需设 `GHOSTTY_VT_PREBUILT_MSVC=1`，并按 Nex 的方式配置 `rust-lld`
  - 这些平台本轮尚未实测

## 实现结构

新增 `ext/ferry-native/src/terminal_ui.rs`，注册原生组件 `FerryTerminal`：

- `Ghost`：持有 `ghostty_vt::Terminal`、`RenderState`、`RowIterator`、`CellIterator`；每次 `feed` 后：
  1. `Terminal::vt_write(bytes)`
  2. 收集 `Terminal::events()`：`PtyWrite`（终端对查询的回复）转成 `onInput` 发回会话
  3. `RenderState::update(&terminal)` → 遍历行/单元格 → 缓存 `RowPaint / CellPaint`（文字、fg/bg、粗体/斜体/下划线、反色）
  4. 处理光标位置和样式（Block / Bar / Underline / Hollow）
  5. `snapshot.clean()`
- 渲染：单个 NSH `canvas`，用 `Painter` 先填背景，再逐行逐格 `fill_rect`（单元格背景、下划线）和 `fill_text`（文字，按单元格宽度定位），最后画光标并处理块光标下的字符重绘。
- 输入：
  - 隐藏原生 `input()` 接收文本输入 / 输入法 composition 事件 / 粘贴提交
  - 普通按键通过 `on_key_with` 绑定，用 `ghostty_vt::key::Encoder` 按程序当前模式编码（legacy / Kitty 键盘协议）
  - 所有输入字节通过组件事件 `onInput({ data })` 传出，由 Workspace 调用 `session.write(data)`
- 尺寸：
  - `on_layout` 收到视图尺寸，用 `text_metrics` 测出等宽字符 cell 宽度与行高，算出 cols/rows
  - `Terminal::resize(cols, rows, cell_w_px, cell_h_px)`，并发出 `onResize({ cols, rows })` 由 Workspace 调 `session.resize`
- Ref API：`write(data)`（喂程序输出）、`reset()`、`focus()`。

## 当前数据流

```text
LocalSession / SshSession worker
  ↓ OutputProcessor（UTF-8 增量解码 + OSC 7 / 标题解析）
  ↓ OutEvent::Data(String)
pump task（NSH 引擎线程）
  ↓ 按 attached terminal id 查 thread-local 终端注册表
FerryTerminal ViewState::feed_bytes -> Ghostty Terminal::vt_write
  ↓ RenderState
RowPaint / CellPaint（缓存） -> Signal rev++
  ↓ canvas 重新执行
NSH Painter 绘制
  （若 terminal id 未注册，退回旧的 onData → TSX ref.write 路径）

键盘 / 输入法 / 粘贴
  ↓ hidden input + on_key_with bindings
ghostty key::Encoder / sink_changed
  ↓ onInput event
Workspace -> session.write(data)
```

输出字节已经不再经过 TSX：`FerryTerminal` 挂载时登记到引擎线程的注册表，`Workspace` 在连接时把 `terminalId` 传给 `SshSession.connect` / `LocalSession.connect`，session 的 pump 任务直接投递给对应终端的 `feed_bytes`。输入和终端查询回复（PtyWrite）仍走组件事件 → TSX → `session.write`。

## 已验证

- `ghostty-vt 0.9.0` 在当前 macOS / Rust 工具链下编译、链接、运行通过（spike 里能生成 snapshot）。
- `nsh check`、`nsh test` 通过。
- 真实 AppKit 窗口测试（`nsh test --target macos`）：
  - 本机终端连接到真实 zsh，屏幕显示彩色 ANSI 输出、提示符与命令结果
  - 键盘输入 `echo hello` + Enter 后真实执行并显示 `hello`
  - 截图确认 canvas 正常绘制（背景、彩色文本、光标）；截图未提交进仓库
- 键盘链路副作用验证（headless）：
  - 本机 PTY：输入 `touch /tmp/ferryghostty` 后文件真实创建
  - SSH（临时本地 OpenSSH）：输入 `touch /tmp/ferryghosttyssh` 后文件真实创建
- 布局：headless 布局测试中终端视图为 950×718，canvas 填满同一区域。
- 滚动回看：`seq 1 120` 后按 Shift+PageUp 两次，真实 AppKit 截图中视口从 85–120 行切到 9–47 行；Shift+PageDown 回到最新输出。
- 选区复制：在真实窗口中拖拽可选中文本（绘制选区高亮）；释放后 `selection_text` 取到选中内容（如 `105`），`onCopy` 触发并在 TSX 调用 `Clipboard.writeText`，平台返回 `"written"`。测试后脚本检查系统剪贴板为空，可能是测试宿主清理了剪贴板，尚未在打包应用里单独复核。
- 滚轮回看、程序鼠标上报（press/motion/release/wheel）、bracketed paste（隐藏 input 的 `onPaste` 经 `ghostty_vt::paste::encode`）、IME 组合态浮层已接入；鼠标上报/滚轮尚未用真实 TUI 程序做端到端验证。
- 搜索：顶栏“查找”打开查找条，输入后调用 libghostty `Search`，自动滚动到选中 match 并高亮（当前 match 橙色、其它 match 暗黄色）；截图验证 `seq 1 120` 搜索 `105` 显示 `1/1`，视口滚到 105 行并高亮。
- 光标闪烁：聚焦时 540ms 切换绘制；输入时重置为显示。
- 链接：识别行内 `http://` / `https://` 文本以及 OSC 8 显式超链接 URI，Ctrl/Cmd+点击发出 `onOpenLink`，TSX 调用 `openUrl`；未做端到端点击验证。
- 终端输出直连：session → thread-local 终端注册表 → `FerryTerminal`，不再经过 JS 字符串中转（detail 见上）。验证：本机 `echo ghostdirect` 后打开查找命中输出。
- 真实 TUI 验证：本机终端运行 `htop`，真实 AppKit 截图确认 alt screen、256 色/主题色、CPU/Mem 条、选中行、F 键栏均正常渲染；`q` 可退出。
- 多会话与分屏（Workspace）：同一主机可开多个终端会话 tab（`+` 新建，`×` 关闭）；支持同时显示两个 pane 的左右分屏（`分屏 / 取消分屏`），点击 pane 会切换活动 pane；真实窗口截图验证两个 pane 独立执行命令（`touch /tmp/ferry-sp1` / `ferry-sp2`）。当前分屏是固定的左右两栏，不支持拖拽调整宽度/上下分屏/多个 pane，且每个 SSH 会话各建一条连接（尚未复用连接）。

## 尚未实现 / 已知限制

- OSC 52 剪贴板读写、Kitty graphics、光标/滚动动画、平滑/逐像素滚动没有做
- 链接点击未做端到端验证（依赖系统 openUrl）
- 搜索未做增量后台 tick / 大 scrollback 分帧（每次变化 `Search::run` 同步跑完）
- 已完成行级 dirty-row 缓存与按行 canvas：`RenderState::next_dirty()` 只重建脏行，每行独立 `Signal` 与 canvas，只有内容变化的行重绘；光标/IME 组合态为独立小 canvas 覆盖层；行数上限 256；开启搜索时每次输出会强制全量刷新；`vim` 与大输出吞吐仍未做基准测试
- 分屏是固定两栏，不支持拖拽调整尺寸、上下分屏、多个 pane；每个 SSH 会话独立连接，尚未做连接复用
- 没有保留 `nsh/base Terminal` 的 fallback 开关
- 未验证 Windows / Linux / iOS / Android 构建；Linux / Android 需要 Zig 0.17

## 下一步

1. 实测 `vim`、`tmux`、中文输入与大输出性能；做 dirty-row 缓存/按行 canvas
2. 用 `less` / 鼠标程序验证鼠标上报、滚轮、选区与 OSC 52
3. 做可拖拽的完整分屏布局、SSH 连接复用；做 Windows / Linux 构建验证，再评估 iOS / Android 的 libghostty-vt 交叉编译


## Dirty-row 优化（追加）

- 原先单个覆盖全屏的 canvas 每次输出都重绘整屏；现在终端改为**每行一个 canvas**：
  - `Ghost::refresh(force_full)` 非强制模式下使用 libghostty `RenderState` 的 `next_dirty()`，只重建 dirty 行；比较旧/新 `RowPaint`，把真正变化的行写入 `dirty_rows`
  - `ViewState.bump()` 只递增这些行的 `Signal<u64>`，对应的行 canvas 闭包重新执行；其余行 canvas 不再重绘
  - 光标与 IME 组合态拆成独立的小 canvas 覆盖层，光标闪烁/移动不会触发整屏重绘
  - 仅 resize / 滚动 / 选区 / 搜索 / reset 等需要全量刷新的操作调用 `refresh(true)`
- 真实 AppKit 窗口验证：`htop` 在行级 canvas 下渲染正常（alt screen、颜色、选中行、F 键栏），退出后旧内容被正确清除；`echo ok` + 搜索高亮正常。
- 当前限制：行 canvas 槽位上限 256；搜索激活期间输出走全量刷新；未做逐行文字 run 合并等进一步优化；未做数值化帧率/吞吐基准。


## Dirty-row 优化第二轮

- **行数不再固定 256**：`RowSignals` 保存组件 owner，按需在 owner 下创建每行 `Signal<u64>`（编辑约束从 256 放宽到 1000 行），`rows_grow_past_256` 单测用 300 行终端通过。
- **搜索激活时不再每次输出全量刷新**：`update_search_ranges` 返回高亮范围是否变化；只有范围变化（新匹配/切换匹配等）才升级为全量刷新，普通输出仍走 `next_dirty` 增量。
- **绘制 run 合并**：`draw_row` 先合并相邻同色背景为单个矩形，再把连续、同风格（fg/bold/italic/underline）的单列 ASCII 单元格合并为一次 `fill_text`；`cell_w` 改为字体真实 advance，保证合并文本与逐格定位对齐。
- **基准/单测**：`cargo test` 新增
  - `incremental_refresh_marks_only_changed_rows`：输入一行只弄脏少数行（而不是 24 行）
  - `rows_grow_past_256`
  - `feed_throughput_probe`：debug 构建下 2500 个 8 字节 chunks 耗时约 418ms（约 5.97 chunks/ms），平均 8.19 个 dirty rows/chunk（滚动输出场景）。
- 真实 AppKit 窗口回归：`htop` 颜色/对齐正常，退出后旧行清除，`echo ok` + 搜索高亮正常。
- 仍未做：逐行文字 run 的跨行/宽字符合并、整窗 FPS 数值基准；搜索激活时遇到高亮范围变化仍会全量刷新一次（这是保持高亮正确的保守策略）。
