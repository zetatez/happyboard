# Changelog

## Rust 重写（兼容性说明）

### 平台范围

- 本 Rust 实现明确限定为 **Linux-only**（X11 与 Wayland 后端）。
- 原 Go 实现中的 macOS（CGEventTap）与 Windows（WH_KEYBOARD_LL + SendInput）后端未移植；在非 Linux 平台运行会输出清晰错误信息（`happyboard supports Linux only ...`）并以退出码 1 退出，而非含糊的 `not yet supported`。
- 原因：本次重写/验证环境仅有 Linux，且无法安装交叉编译目标（工具链镜像不可用），不保留未验证的半成品后端。

### 正向差异（相对旧 Go 实现的行为改进）

- **X11 `_NET_WM_PID` 读取支持 32 位格式**：`src/platform/x11.rs` 的 `get_window_property` 对 32 位属性（`_NET_WM_PID` 的标准格式）使用 `value32()` 解析；旧 Go 实现 `internal/window/x11/monitor.go:140` 只处理 `format == 8`，导致 PID 常为空、`process_name` 匹配失效。现在 PID 与 `/proc/<pid>/comm` 进程名可正常获取。
- **X11 `text_input` 遵循 `delay` 配置**：当 `xclip` 不可用回退到 `xdotool type` 时，改为传递 `--delay <delay>`（`delay > 0` 时）；旧 Go 实现与剪贴板粘贴路径仍不等待逐字符延迟。

### 已知未接线/未实现项（与旧 Go 版一致）

- `internal` 动作 `reload_config` / `toggle_hijack` / `switch_profile:<name>` 仅记录 info 日志（Go 版主程序同样未接线 `OnInternal`）。
- 配置热重载（fsnotify Watch）、`--safe-mode` / `--enable` / `--disable` 启动参数未实现。
- Wayland 窗口聚焦仅支持 Hyprland/Sway（`hyprctl` / `swaymsg`），其他合成器回退默认 Profile。
- Wayland `type_text` 不支持非 ASCII 字符（uinput 限制，记录 warn 并跳过）。

### 已知差异（与旧 Go 版不完全等价）

- 未知 action `type` 的错误改为在 `config::validate` 中输出 `profile %q action[%d]: unknown action type %q`（与 Go 对齐）；退出码仍为 1。
