# HappyBoard - Linux 桌面键盘控制器设计稿（Rust 实现）

## 1. 概述

基于 Rust 的桌面键盘控制器，明确限定为 **Linux-only**（X11 / Wayland）；macOS 与 Windows 平台后端在 Go 原实现中存在，但本次 Rust 重写未移植（非 Linux 平台启动时输出明确错误信息并以退出码 1 退出）。

**核心功能**：

1. **热键动作** - 按键组合触发 shell 命令 / 内置动作 / 文本输入
2. **应用感知 Profile** - 检测聚焦窗口，自动切换动作方案
3. **劫持开关** - 可配置默认开关状态，支持运行时 toggle 按键切换

> 说明：按键映射（from->to 重映射）因软件层面无法完美实现（修饰键状态、抢占竞争、平台差异等），已从设计中移除。保留按键触发 shell 命令、内置动作、文本输入三类动作。

**平台支持**：

 | 平台            | 后端                              | 状态                       |
 | ------          | ------                            | -----                      |
 | Linux / X11     | XGrabKey + XTest (+ xclip/xdotool) | 已实现                    |
 | Linux / Wayland | evdev + uinput                    | 已实现                     |
 | macOS           | CGEventTap + CGEventPost          | 不支持（Linux-only，明确报错退出） |
 | Windows         | WH_KEYBOARD_LL + SendInput        | 不支持（Linux-only，明确报错退出） |

> Linux 启动时通过 `XDG_SESSION_TYPE` / `DISPLAY` / `WAYLAND_DISPLAY` 自动检测 X11/Wayland，也可配置强制指定。Rust 实现为纯 Rust，无需 CGO 或 C 编译器。

---

## 2. 平台抽象层

### 2.1 设计原则

接口驱动 + 编译期平台选择。三组平台无关 trait，各平台独立实现，通过 Rust `#[cfg(target_os = ...)]` 选择。

**平台无关层**（共享）：
- `config` / `dispatch` / `profile`
- `engine` (shell/internal/text_input)
- `script` / `keydef` (统一按键名) / `logger`

**平台接口**（`src/hook.rs`、`src/inject.rs`、`src/window.rs`）：
- `KeyboardHook` - 拦截/监听键盘事件
- `KeyInjector` - 注入合成按键
- `WindowFocusMonitor` - 监控窗口聚焦

### 2.2 核心接口

```rust
pub trait KeyboardHook: Send + Sync {
    fn start(&self) -> Result<()>;
    fn stop(&self) -> Result<()>;
    fn update_grabs(&self, combos: &[KeyCombo]) -> Result<()>;   // 更新动作触发键 grab（Profile 切换时调用）
    fn set_toggle_grab(&self, combo: &KeyCombo) -> Result<()>;   // 设置 toggle 按键（始终 grab，不受 Pause/Resume 影响）
    fn pause(&self) -> Result<()>;                               // 释放动作 grab，保留 toggle key grab
    fn resume(&self) -> Result<()>;                              // 恢复动作 grab
    fn set_handler(&self, handler: EventHandler);
}

pub trait KeyInjector: Send + Sync {
    fn tap_key(&self, key_name: &str) -> Result<()>;
    fn type_text(&self, text: &str, delay_ms: i32) -> Result<()>;
    fn close(&self) -> Result<()>;
}

pub trait WindowFocusMonitor: Send + Sync {
    fn start(&self, on_change: FocusCallback) -> Result<()>;
    fn stop(&self) -> Result<()>;
}
```

`EventHandler = Arc<dyn Fn(KeyEvent) -> bool + Send + Sync>`，返回 `true` 表示消费原始按键事件。

### 2.3 统一数据结构

```rust
pub enum KeyEventType { Press, Release }

pub enum Modifier { Ctrl, Shift, Alt, Super, Hyper }

pub struct KeyCombo {
    pub modifiers: Vec<Modifier>,
    pub key: String,
}

pub struct KeyEvent {
    pub event_type: KeyEventType,
    pub key_name: String,      // 统一按键名，如 "a", "f1", "left"
    pub modifiers: Vec<Modifier>,
}

pub struct WindowInfo {
    pub window_id: i64,
    pub title: String,
    pub app_id: String,        // 平台特定：Linux/X11=WM_CLASS, Wayland=app_id, macOS=Bundle ID, Windows=可执行文件名
    pub process_name: String,
    pub pid: i32,
}
```

### 2.4 AppID 平台映射

配置中 `app_id` 为正则表达式，匹配当前平台 AppID：

 | 平台          | AppID 来源                | 示例                          |
 | ------        | -----------               | ------                        |
 | Linux/X11     | WM_CLASS（res_class 优先，回退 res_name） | `"Code"`, `"firefox.Firefox"` |
 | Linux/Wayland | app_id（Hyprland class / Sway app_id 或 window_properties.class） | `"code"`, `"firefox"` |
 | macOS         | Bundle Identifier（未移植）          | `"com.microsoft.VSCode"`      |
 | Windows       | 进程可执行文件名（未移植）           | `"Code.exe"`                  |

---

## 3. 系统架构

```
KeyboardHook (平台实现)
  │ key events
  ▼
Dispatcher ──► toggle_key 检查（始终生效）
  │                ──► enabled 检查（禁用则放行）
  │
  └──► ActionEngine ──► script::run_shell (shell/internal)
                      ──► KeyInjector (text_input 类型逐字符输入)

WindowFocusMonitor (平台实现) ──► ProfileManager ──► 切换 ActiveRules
                                                  ──► KeyboardHook.update_grabs()
```

**数据流**：

1. `KeyboardHook` 拦截键盘事件，转换为统一 `KeyEvent`
2. `Dispatcher` 优先检查 toggle key（始终生效），再检查 enabled 状态，然后分发到 ActionEngine（先当前 Profile，再回退 default Profile）
3. `WindowFocusMonitor` 监控聚焦窗口变化，通知 `ProfileManager` 切换规则集，并触发 `update_grabs()`

---

## 4. 数据模型

### 4.1 KeyCombo

YAML 支持简写：`"ctrl+shift+p"` 自动解析为 `{modifiers: [ctrl, shift], key: "p"}`；也支持映射形式：

```yaml
trigger:
  modifiers: [ctrl, shift]
  key: p
```

- 修饰键别名：`ctrl`/`control`/`ctl`、`shift`、`alt`/`option`/`opt`、`super`/`cmd`/`command`/`meta`/`win`、`hyper`/`capslock`
- 修饰键按 `ctrl < shift < alt < super < hyper` 排序规范化，key 统一转小写

### 4.2 ActionRule

```rust
pub enum ActionType {
    Shell,      // "shell": 执行 shell 命令
    Internal,   // "internal": 内置动作
    TextInput,  // "text_input": 文本输入宏
}

pub struct ActionRule {
    pub trigger: KeyCombo,
    pub action_type: Option<ActionType>, // YAML 字段名 "type"
    pub command: String,  // shell/internal 使用
    pub r#async: bool,    // 是否异步执行
    pub text: String,     // text_input 类型使用
    pub enter: bool,      // text_input: 输入后是否回车
    pub delay: i32,       // text_input: 字符间延迟(ms)
}
```

### 4.3 Profile

```rust
pub struct AppMatcher {
    pub app_id: String,        // 正则匹配 AppID
    pub process_name: String,  // 正则匹配进程名
    pub title: String,         // 正则匹配窗口标题
}

pub struct Profile {
    pub name: String,
    pub description: String,
    pub r#match: Vec<AppMatcher>,  // 任一匹配即激活
    pub is_default: bool,
    pub actions: Vec<ActionRule>,
}
```

### 4.4 Config

```rust
pub struct Config {
    pub profiles: Vec<Profile>,
    pub log_level: String,       // 缺省 "info"
    pub hijack_enabled: bool,    // 启动时是否开启劫持，YAML 缺省 true
    pub toggle_key: KeyCombo,    // 运行时切换开关的按键
    pub platform: PlatformConfig,
}

pub struct PlatformConfig {
    pub linux: LinuxConfig,
}

pub struct LinuxConfig {
    pub backend: String, // "auto" | "x11" | "wayland"，缺省 "auto"
}
```

> 与 Go 原实现一致：YAML 中未知字段被忽略；`capslock_as_modifier` 等设计稿中的扩展字段当前未实现（Go 版同样未实现，配置中会被忽略）。

---

## 5. 配置文件

路径（所有平台统一）：`~/.config/happyboard/config.yaml`，也可通过 `-config` 指定。

### 示例

见仓库根目录 [`config.yaml`](config.yaml)。示例片段：

```yaml
log_level: "info"
hijack_enabled: true
toggle_key: "ctrl+shift+h"

platform:
  linux:
    backend: "auto"               # auto | x11 | wayland

profiles:
  - name: "default"
    description: "全局默认动作"
    is_default: true
    actions:
      - trigger: "ctrl+shift+p"
        type: "shell"
        command: "rofi -show drun"
        async: true
      - trigger: "ctrl+shift+r"
        type: "internal"
        command: "reload_config"
      - trigger: "f1"
        type: "text_input"
        text: "Hello, World!"
        enter: true
      - trigger: "ctrl+f2"
        type: "text_input"
        text: |
          多行文本第一行
          多行文本第二行

  - name: "vscode"
    description: "VS Code 专用动作"
    match:
      - app_id: "Code"                    # Linux
      - app_id: "com.microsoft.VSCode"    # macOS（未移植）
      - app_id: "Code.exe"                # Windows（未移植）
    actions: []
```

> 同一 Profile 的 `match` 可包含多平台规则，运行时只匹配当前平台 AppID。

**配置校验**（`config::validate`，错误消息与 Go 版保持一致）：

- 至少一个 `is_default: true` 的 Profile
- `toggle_key`（非空时）必须是合法按键组合
- 每个 action 的 `trigger` 必须是合法按键名（`keydef` 统一表）
- 同一 Profile 内不允许重复 trigger（按规范化 combo key 比较）
- trigger 不允许与 `toggle_key` 冲突
- `text_input` 必须提供非空 `text`；`shell`/`internal` 必须提供非空 `command`
- 未知 action 类型报错

---

## 6. 平台实现

### 6.1 Linux / X11

 | 功能     | 机制                                              |
 | ------   | ------                                            |
 | 按键拦截 | `XGrabKey` - grab 动作触发组合键，阻止原始事件      |
 | 按键注入 | `XTest` (`xtest_fake_input`) - 发送合成按键事件    |
 | 窗口聚焦 | `GetInputFocus` 轮询 + `_NET_WM_NAME`/`WM_NAME` + `WM_CLASS` + `_NET_WM_PID` |

Rust 实现使用 `x11rb` 纯协议连接（支持 `XGrabKey` 与 `xtest` 扩展），无需链接 `libX11`/CGO。

- grab 时针对 Lock/Mod2 组合注册 4 个修饰掩码变体（与 Go 版一致），失败的变体记 debug 日志，全部失败记 warn 日志
- 事件循环每 50ms 轮询 `poll_for_event()`，收到 `KeyPress`/`KeyRelease` 后经 `Dispatcher.handle_event()` 分发；返回 `true` 时 `allow_events(AsyncKeyboard)` 消费原事件，否则 `allow_events(ReplayKeyboard)` 放行
- 收到 `MappingNotify` 时刷新键盘映射缓存
- 窗口监控每 300ms 轮询一次，按 `window_id` 变化触发回调；PID 对应的进程名读 `/proc/<pid>/comm`

**文本输入**（`type_text`）：优先通过 `xclip` 写入 primary/clipboard 并发送 `xdotool key Shift+Insert` 粘贴，结束后恢复原剪贴板内容；`xclip` 不可用时回退到 `xdotool type`，并在 `delay > 0` 时传入 `--delay <delay>`（`delay == 0` 时保持旧行为不传延迟）。

**CapsLock**：`capslock` 修饰别名映射为 Hyper（X11 Mod3），未做 xmodmap 重映射（与 Go 版一致）。

### 6.2 Linux / Wayland

Wayland 安全模型阻止客户端全局拦截/注入按键。采用 **evdev + uinput** 内核级方案，绕过合成器限制，兼容所有 Wayland 合成器。

 | 功能     | 机制                                                 |
 | ------   | ------                                               |
 | 按键拦截 | evdev `EVIOCGRAB` - 独占键盘设备，阻止事件到达合成器 |
 | 按键注入 | uinput - 创建虚拟键盘 `happyboard-virtual-keyboard`，写入 `input_event` |
 | 窗口聚焦 | Hyprland（`hyprctl activewindow -j`）/ Sway（`swaymsg -t get_tree`）/ fallback 默认 Profile |

纯 Rust 实现（`evdev` crate + uinput），无需 CGO。

**拦截模型**（与 X11 的关键差异）：

```
X11:  XGrabKey 选择性拦截特定组合，其他键直达应用
Wayland: EVIOCGRAB 独占整个键盘设备，所有事件经 Hook 处理：
  - 匹配动作 -> 消费原始事件，执行动作（脚本/内置/文本输入）
  - 不匹配 -> 通过 uinput 重新注入原始事件（透传）
```

因此 `update_grabs()` / `set_toggle_grab()` 在 Wayland 下为 no-op（设备始终整机 grab，组合键匹配与 toggle 由 Dispatcher 完成，不再保留 Go 版只写不读的 `combos`/`toggleCombo` 死字段）；`pause()` / `resume()` 当前为 no-op（与 Go 版一致，实际禁用逻辑由 Dispatcher 的 enabled 状态完成）。

**evdev 设备发现**：遍历 `/dev/input/event*`（`evdev::raw_stream::enumerate()`），筛选包含 `KEY_ENTER`/`KEY_SPACE`/`KEY_A` 的键盘设备，逐个 `EVIOCGRAB` 并启动读线程（非阻塞读取，`WouldBlock` 时休眠 5ms）。

**事件处理**：修饰键（29/97 ctrl、42/54 shift、56/100 alt、125/126 super）更新内部状态并透传；未知按键直接透传；已知键按下时交给 handler，返回 `true` 则标记 suppressed 并吞掉后续 release/repeat，否则透传；release 时若此前被 suppressed 则丢弃，否则通知 handler 并透传。

**窗口聚焦检测**：

 | 合成器                     | 方案                                      | 获取信息      |
 | --------                   | ------                                    | ---------     |
 | Hyprland                   | `hyprctl activewindow -j`                  | app_id, title, pid |
 | Sway                       | `swaymsg -t get_tree` 递归查找 focused 节点 | app_id（回退 window_properties.class）, title, pid |
 | 其他/未知                  | fallback: 默认 Profile（空 WindowInfo）     | -             |

> GNOME Shell / KDE DBus 与 wlroots 协议绑定未实现（Go 原实现亦未实现）。

**非 ASCII 字符**：uinput 无直接 Unicode 支持，`type_text` 对非 ASCII 字符记 warn 并跳过；ASCII 字符通过按键序列（含 Shift 组合）逐个注入，默认字符间隔 10ms（`delay` 为 0 时）。

**权限要求**：用户需在 `input` 组（读 evdev 设备）且有 `/dev/uinput` 写权限（或加入 `uinput` 组）。

### 6.3 macOS / Windows（不支持）

Go 原实现包含基于 CGEventTap（macOS）与 WH_KEYBOARD_LL（Windows）的后端；本次 Rust 重写明确限定为 Linux-only，未移植这两个平台：

- `src/platform/mod.rs` 的 `unsupported_platform_message()` 生成清晰错误信息 `happyboard supports Linux only (X11 and Wayland backends); this build targets <os>, which has no platform backend (the Go implementation's macOS/Windows backends were not ported)`，进程以退出码 1 退出
- 原因：验证环境仅有 Linux，且无法安装交叉编译目标（工具链镜像不可用），不保留未验证的后端
- 配置解析、校验、KeyCombo 规范化、keydef 映射表（含 MacCode / WinVK 数值）以及所有平台无关逻辑均为跨平台代码，已可直接复用

---

## 7. 统一按键命名 (keydef)

平台无关按键名，各平台映射到本地 keycode：

- 修饰键：`ctrl`, `shift`, `alt`, `super`(macOS=Cmd), `hyper`
- 字母/数字：`a`-`z`, `0`-`9`
- 功能键：`f1`-`f12`
- 特殊键：`space`, `enter`, `tab`, `esc`, `backspace`, `delete`, `insert`, `home`, `end`, `page_up`, `page_down`
- 方向键：`left`, `right`, `up`, `down`
- 其他：`capslock`, `print`, `scroll_lock`, `num_lock`
- 符号键：`minus`, `equal`, `left_bracket`, `right_bracket`, `backslash`, `semicolon`, `quote`, `backtick`, `comma`, `period`, `slash`

```rust
pub struct KeyMapping {
    pub name: &'static str,
    pub x11_sym: u32,
    pub evdev_code: u16,
    pub mac_code: i32,
    pub win_vk: u16,
}
```

`src/keydef.rs` 提供 `key_map()`、`normalize()`、`normalize_combo()`、`combo_key()`、`x11_key_sym()`、`x11_modifier_mask()`、`evdev_code()`、`evdev_modifier_code()`、`evdev_code_to_name()`、`mac_key_code()`、`win_vk_code()`。

---

## 8. 模块设计

### 8.1 Dispatcher

事件处理优先级（短路求值，`src/dispatch.rs`）：

```
0. ToggleKey 检查  - 切换劫持开关（始终生效，即使劫持已禁用）
1. Enabled 检查    - 若禁用，直接放行
2. ActionEngine    - 当前 ActiveRules 匹配（shell/internal/text_input）
3. Default 回退    - 若当前 Profile 不是 default，再匹配 default Profile
4. 放行            - 无匹配
```

```rust
pub fn handle_event(&self, ev: &KeyEvent) -> bool {
    // 0. toggle key（始终检查，仅 KeyPress）
    if toggle_matches(ev) { self.toggle_hijack(); return true; }
    // 1. 禁用则放行
    if !self.is_enabled() { return false; }
    // 2. Action 匹配（active，然后 default）
    ...
}
```

`toggle_hijack()` 翻转 `enabled`，启用时调用 `hook.resume()`，禁用时调用 `hook.pause()`；失败的 hook 调用仅记录错误日志。

### 8.2 ActionEngine

 | 类型         | 实现                   | 关键字段                 |
 | ------        | ------                 | ---------                |
 | `shell`      | `script::run_shell`    | `command`, `async`       |
 | `internal`   | 内置函数               | `command`                |
 | `text_input` | KeyInjector 逐字符输入 | `text`, `enter`, `delay` |

**内置动作**：`reload_config` / `toggle_hijack` / `switch_profile:<name>`（与 Go 版一致：主程序未接线 `OnInternal`，因此当前仅记录 info 日志 “internal action (no handler wired)”）。

**text_input 类型执行**（与 Go 版一致）：

```rust
std::thread::spawn(move || {
    std::thread::sleep(Duration::from_millis(150));
    injector.type_text(&text, delay);
    if enter { injector.tap_key("enter"); }
});
```

**Shell 平台适配**：Linux/macOS 用 `sh -c <command>`，Windows 用 `cmd /c <command>`；同步执行会检查退出状态并在失败时返回错误，异步执行在后台线程运行并记录错误日志。

### 8.3 ProfileManager

```rust
pub struct ActiveRules {
    pub profile: Profile,
    pub actions: ActionEngine,
}
```

**匹配逻辑**：遍历非默认 Profile，任一 `AppMatcher`（app_id / process_name / title 任一正则匹配）即激活；无效正则记 warn 并跳过；无匹配则用默认 Profile（缺省为第一个 `is_default`，若均非 default 则取第一个 Profile）。

**切换流程**：聚焦事件 → 匹配 Profile → 与当前 Profile 同名则忽略 → 构建新 ActiveRules → 触发 `on_changed(current, default)` 回调 → 主程序若 enabled 则 `hook.update_grabs()`。

### 8.4 Config

- `config::load(path)` / `config::parse(&str)`：YAML 解析，缺省值 `log_level="info"`、`hijack_enabled=true`、`platform.linux.backend="auto"`
- 默认路径：`$HOME/.config/happyboard/config.yaml`
- 校验：`config::validate(&mut Config)`（见第 5 节）
- 配置热重载（fsnotify Watch）在 Go 原实现中仅在设计稿提及，代码未实现；Rust 版同样未实现。

### 8.5 劫持开关（Toggle）

```yaml
hijack_enabled: true            # 启动时是否开启劫持
toggle_key: "ctrl+shift+h"     # 运行时切换开关
```

 | 状态   | 动作 grab  | Toggle key grab   | 事件处理                 |
 | ------ | ---------- | ----------------- | ---------                |
 | 启用   | 已注册     | 已注册            | 正常匹配                 |
 | 禁用   | 已释放     | 已注册            | 除 toggle key 外全部放行 |

**平台实现**：
- Linux/X11：`pause()` 释放动作 XGrabKey，保留 toggle key XGrabKey；`resume()` 重新注册动作 grab
- Linux/Wayland：grab 全设备，Dispatcher 的 enabled 状态决定是否执行动作

**安全保证**：toggle key grab 在任何状态下保持注册，防止锁死。若未配置 toggle_key，状态固定为 `hijack_enabled` 值。

---

## 9. 项目结构

```
happyboard/
├── Cargo.toml  Cargo.lock
├── src/
│   ├── main.rs                    # CLI 入口：-config 参数、启动接线、信号与优雅退出
│   ├── lib.rs                     # 模块导出
│   ├── config.rs                  # 配置结构体、解析、校验、默认路径
│   ├── hook.rs                    # KeyboardHook trait + KeyEvent/KeyCombo/Modifier + YAML 反序列化
│   ├── keydef.rs                  # 统一按键名 + 平台映射表 + 组合键规范化
│   ├── inject.rs                  # KeyInjector trait
│   ├── window.rs                  # WindowFocusMonitor trait + WindowInfo
│   ├── dispatch.rs                # Dispatcher + 劫持开关
│   ├── engine.rs                  # ActionEngine (shell/internal/text_input)
│   ├── profile.rs                 # ProfileManager + 窗口正则匹配
│   ├── script.rs                  # Shell 命令执行
│   ├── logger.rs                  # 日志级别解析与简单 logger
│   └── platform/
│       ├── mod.rs                 # 平台组件创建、Linux 后端自动检测
│       ├── linux.rs               # Linux 组件装配（x11 / wayland）
│       ├── x11.rs                 # X11 KeyboardHook / KeyInjector / WindowFocusMonitor
│       └── wayland.rs             # Wayland KeyboardHook / KeyInjector / WindowFocusMonitor
├── config.yaml  Makefile  happyboard.service
└── README.md  DESIGN.md  LICENSE
```

**平台初始化**（`src/platform/mod.rs` + `linux.rs`）：

```rust
pub fn create_components(cfg: &Config) -> Result<Components> // Linux: linux::create(cfg)，其他: bail!(unsupported_platform_message(<os>))
// linux::create: backend = cfg.platform.linux.backend（"auto" 时读 XDG_SESSION_TYPE / DISPLAY / WAYLAND_DISPLAY）
//   "x11" -> X11Hook + X11Injector + X11Monitor
//   "wayland"（或未知值回退）-> WaylandInjector + WaylandHook + WaylandMonitor
```

---

## 10. 依赖

**Cargo 依赖**：

 | 库                             | 用途                            |
 | ----                           | ------                          |
 | `serde` / `serde_yaml`         | YAML 配置解析与结构体反序列化   |
 | `regex`                        | AppMatcher 正则匹配             |
 | `anyhow`                       | 错误类型                        |
 | `log`                          | 日志宏（info/warn/error/debug） |
 | `signal-hook`                  | SIGINT/SIGTERM 退出处理         |
 | `x11rb`（feature: xtest）      | X11 协议连接、XGrabKey、XTest   |
 | `evdev`（Linux）               | evdev 设备读取 + uinput 虚拟键盘 |
 | `serde_json`                   | Hyprland/Sway JSON 解析         |
 | `libc`                         | fcntl 非阻塞设置                |

**系统依赖**：
- Linux/X11：无 C 库依赖（纯协议实现）；`type_text` 运行期需要 `xclip` 与 `xdotool`（缺失时回退/跳过）
- Linux/Wayland：无额外库，需 `input` + `/dev/uinput` 组权限
- macOS/Windows：不支持（Linux-only，明确报错退出）

---

## 11. 关键流程

### 11.1 启动

```
main()
  ├── 解析 -config / --help
  ├── config::load + config::validate + logger 初始化
  ├── platform::create_components（hook / injector / monitor）
  ├── ProfileManager::init(config.profiles)
  ├── Dispatcher::init(config.hijack_enabled, config.toggle_key)
  ├── if enabled && combos non-empty: Hook.update_grabs(combos)
  ├── Hook.set_toggle_grab(config.toggle_key)          # 始终注册 toggle key
  ├── ProfileManager.on_changed → if enabled: Hook.update_grabs()
  ├── Hook.set_handler(|ev| Dispatcher.handle_event(&ev))
  ├── WindowFocusMonitor.start → ProfileManager.on_window_focus()
  ├── Hook.start()
  └── 信号监听（SIGINT/SIGTERM）→ 优雅退出（hook.stop / injector.close / monitor.stop）
```

### 11.2 文本输入

```
用户按下 F1 (type:"text_input" action)
  → Hook 拦截 → Dispatcher → ActionEngine 匹配
  → 后台线程 sleep 150ms → TypeText("Hello") → if enter: TapKey("enter")
```

### 11.3 Profile 切换

```
用户切换窗口 (Terminal → VS Code)
  → WindowFocusMonitor 检测变化
  → ProfileManager 匹配 "vscode" Profile
  → on_changed 回调 → Hook.update_grabs(): 释放旧 grab → 注册新 grab
```

### 11.4 Toggle 切换

```
用户按下 Ctrl+Shift+H (toggle_key)
  → Dispatcher 匹配 toggle_key → toggle_hijack()
  → enabled = !enabled
  → if enabled:  Hook.resume()  (重新注册动作 grab)
  → if !enabled: Hook.pause()   (释放动作 grab，toggle key grab 保留)
```

---

## 12. 安全与权限

 | 平台          | 权限                          | 引导                                     |
 | ------        | ------                        | ------                                   |
 | Linux/X11     | 无特殊                        | -                                        |
 | Linux/Wayland | `input` + `/dev/uinput`（必需） | 启动失败时报错（no keyboard devices found / failed to open /dev/uinput） |

**命令行参数**（与 Go 原实现保持一致）：
- `-config <path>` / `--config <path>` / `-config=<path>` - 指定配置文件路径
- `-h` / `--help` - 打印用法
- 未定义参数：打印 `flag provided but not defined: <arg>` + usage，退出码 2

> 设计稿中的 `--safe-mode` / `--enable` / `--disable` 在 Go 原实现中未实现，Rust 版同样未实现（未定义参数会报错退出）。

---

## 13. 构建

```makefile
build:   cargo build --release && mkdir -p bin && cp target/release/happyboard bin/happyboard
run:     build 后执行 ./bin/happyboard -config config.yaml
dev:     cargo run -- -config config.yaml
fmt:     cargo fmt --check && cargo clippy --all-targets --all-features -- -D warnings
test:    cargo test --all-targets
install: 构建 + 安装到 /usr/local/bin/happyboard + 安装并启用 systemd 用户服务
clean:   rm -rf bin/ target/
```

> 纯 Rust 实现，无需 CGO；标准验证命令：`cargo fmt --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets`、`cargo build --release`。

---

## 14. 风险与缓解

 | 风险                               | 缓解                                  |
 | ------                             | ------                                |
 | XGrabKey 冲突                      | 日志记录 grab 失败的键                |
 | Wayland evdev 独占导致多键盘问题   | 支持同时 grab 多个键盘设备            |
 | Wayland 窗口聚焦不可用             | fallback 至默认 Profile               |
 | 非 ASCII 文本在 Wayland 下无法输入 | 逐字符检查，记录 warn 并跳过          |
 | 配置错误锁死键盘                   | toggle key 始终可切换                 |
 | 平台按键映射差异                   | keydef 统一映射表 + 单元测试          |
 | macOS/Windows 后端未移植           | 启动时明确报错退出，不静默降级        |
 | Wayland 读线程持有 hook 裸指针     | stop() 先置 stopped 再 join 所有线程；hook 由 Arc 持有并存活至 join 之后 |

---

## 15. 未来扩展

- macOS（CGEventTap）与 Windows（WH_KEYBOARD_LL）后端移植
- 配置热重载（fsnotify/notify）与 `reload_config` / `toggle_hijack` / `switch_profile:<name>` 内置动作接线
- `--safe-mode` / `--enable` / `--disable` 启动参数
- GNOME Shell / KDE DBus 与 wlroots 窗口聚焦检测
- GUI 配置工具
- 按键序列映射（Vim 风格 `g g` -> `Home`）
- 按住超时映射
- 按键使用统计
