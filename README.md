# happyboard

Linux 桌面热键控制器（Rust 实现，Linux-only）——按键触发 shell 命令 / 内置动作 / 文本输入，支持应用感知 Profile 自动切换。

## 功能

 | 类型         | 说明                                                                  |
 | ---          | ---                                                                   |
 | `shell`      | 按键触发 shell 命令（支持异步）                                       |
 | `internal`   | 内置动作占位：`reload_config` / `toggle_hijack` / `switch_profile:<name>`（当前仅记录日志，尚未接线；与原 Go 版一致） |
 | `text_input` | 按键输入文本宏（支持多行、延迟、回车）                                |
 | Profile      | 根据聚焦窗口自动匹配动作方案                                          |
 | Toggle       | 运行时开关劫持（热键切换 + 默认状态配置）                             |

## 快速开始

```yaml
# ~/.config/happyboard/config.yaml
log_level: "info"
hijack_enabled: true
toggle_key: "ctrl+shift+x"

profiles:
  - name: "default"
    is_default: true
    actions:
      - trigger: "ctrl+shift+p"
        type: "shell"
        command: "rofi -show drun"
        async: true
      - trigger: "f1"
        type: "text_input"
        text: "Hello, World!"
        enter: true
```

```bash
happyboard                    # 启动
happyboard -config path.yaml  # 指定配置
happyboard --help             # 命令行帮助
```

> 启动时劫持开关状态由配置文件中 `hijack_enabled` 字段控制（缺省为 `true`）。

## 平台

 | 平台          | 后端                              | 状态                       |
 | ---           | ---                               | ---                        |
 | Linux/X11     | XGrabKey + XTest (+ xclip/xdotool) | 已实现                    |
 | Linux/Wayland | evdev + uinput                    | 已实现                     |
 | macOS         | CGEventTap                        | 不支持（Linux-only）       |
 | Windows       | WH_KEYBOARD_LL + SendInput        | 不支持（Linux-only）       |

> 本 Rust 重写明确限定为 **Linux-only**：macOS/Windows 后端未移植（原 Go 版本的 `internal/hook/{darwin,windows}` 等实现已移除），在非 Linux 平台运行会输出清晰错误信息（`happyboard supports Linux only ...`）并以退出码 1 退出。

> Linux 启动时通过 `XDG_SESSION_TYPE` / `DISPLAY` / `WAYLAND_DISPLAY` 自动选择 X11 或 Wayland 后端，也可在 `platform.linux.backend` 中强制指定 `auto` / `x11` / `wayland`。

## 构建

```bash
cargo build --release  # 构建 target/release/happyboard
make                   # 构建并复制到 bin/happyboard
make dev               # cargo run -- -config config.yaml
make run               # 构建并启动 ./bin/happyboard -config config.yaml
make fmt               # cargo fmt --check + cargo clippy -D warnings
make test              # cargo test --all-targets
make install           # 安装到 /usr/local/bin 并启用 systemd 用户服务
```

需安装 Rust 工具链（stable）与 Cargo。Linux/X11 后端为纯 Rust（`x11rb` 直接使用 X11 协议与 XTest 扩展），无需 CGO 或 C 编译器；文本输入会调用系统的 `xclip`/`xdotool` 完成剪贴板粘贴。

Linux/Wayland 后端为纯 Rust（`evdev` + uinput），需要 `input` 组权限（读取 `/dev/input/event*`）与 `/dev/uinput` 写权限。

## 配置参考

见 [`config.yaml`](config.yaml)，默认路径为 `~/.config/happyboard/config.yaml`。

完整设计文档见 [`DESIGN.md`](DESIGN.md)。

兼容性变更与正向差异见 [`CHANGELOG.md`](CHANGELOG.md)。
