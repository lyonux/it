# IT（Infra Tool）

IT 是一个使用 **纯 Rust + Native Shell（NSH）** 实现的跨平台基础设施工具。本期提供网络下载测速面板，面向 Web、macOS、Windows、Android 和 iOS；业务与 UI 代码均使用 Rust，不手写 JavaScript/TypeScript。

## 当前功能

- 内置 Cloudflare Speed、Cachefly，支持自定义 HTTP/HTTPS 地址的添加、删除与本地保存。
- 1～128 个异步下载工作循环，单次响应结束后继续下一次请求。
- 总流量限制、所有线程共享的带宽限制、累计有效流量与平均速度展示。
- 开始、暂停、继续；暂停后可修改配置，累计结果不清零。
- 保存不可变测速快照、切换查看、确认删除、确认重置。
- 配置与历史记录使用本地持久化，不上传至项目方服务器。
- NSH 原生控件、键盘操作、可读名称、安全区与单栏响应式布局。

## 测速口径

- 有效流量仅包含实际读取的响应正文字节；流量换算采用 1024 进制。
- 平均速度 = 累计有效字节 × 8 ÷ 有效测速时长；界面速率采用十进制单位。
- 本轮首个有效字节到达前不计时；之后运行状态持续计时，暂停、失败、达到上限或系统中断时停止。
- 失败后再次开始保留本轮统计并继续累计，不重复提交旧任务事件。
- 只有确认“重置”才清空当前统计并恢复默认配置；自定义地址与已保存记录保留。
- 历史记录不设应用层条数上限，仅受本地存储能力与配额限制，不自动覆盖旧记录。
- 启动应用不会自动开始测速，必须点击“开始”。

## 技术结构

- NSH 固定为 `0.12.0`，Rust 工具链固定为 `1.101.0`，依赖由 `Cargo.lock` 锁定。
- `src/core/`：配置、状态机、统计、循环下载、共享令牌桶和不可变记录。
- `src/platform/`：原生 reqwest 流式正文、Web Fetch/ReadableStream、生命周期和持久化。
- 原生存储使用 redb 事务，位于 NSH `data_dir()` 的应用私有目录；Web 使用 IndexedDB。
- `src/ui/`：NSH 主页面、地址管理、信息弹层、历史视图和设计 tokens。
- `tests/`：单元测试、NSH 无头 UI 测试及仅连接 `127.0.0.1` 的受控 HTTP 集成测试。

NSH Rust `fetch` 返回完整响应体，因此测速不使用该 API，以免将大文件读入内存。Web 的 WASM 胶水代码由构建工具生成，不属于手写业务代码。

## 构建与运行

安装固定版本的 NSH CLI：

```sh
cargo install nsh-cli --version =0.12.0 --locked
nsh --version
```

安装项目锁定的 Rust 工具链：

```sh
rustup toolchain install 1.101.0 --profile minimal --component rustfmt,clippy
rustup target add wasm32-unknown-unknown
```

Linux 还需要 GTK 4.14+、`libgtk-4-dev`、Clang 和 LLVM。其他平台的 SDK 要求见 [NSH 安装文档](https://nsh.dev/docs/installation)。

```sh
# 当前桌面系统
nsh run

# Web
nsh run --target web
nsh package --target web

# Linux（GTK 4）；nsh 会以自带的 ld.lld 链接，需要 clang 作为 cc（例如 CC=clang）
nsh package --target linux

# Android（需要 SDK、NDK、JDK 和设备/模拟器）
nsh run --target android
nsh package --target android

# iOS（需要 macOS、Xcode 和模拟器运行时）
nsh run --target ios
nsh package --target ios-simulator

# macOS / Windows
nsh package --target macos
nsh package --target windows
```

也可在当前桌面系统直接运行：

```sh
cargo run
```

## 测试

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets --no-fail-fast
```

`tests/` 分三层：`src/` 内的单元测试覆盖配置解析、计时口径、状态机、共享令牌桶、快照不可变与存储恢复；`tests/ui.rs` 用 NSH 无头驱动检查首次启动默认值、信息弹层、地址校验和保存按钮状态；`tests/network.rs` 只连接 `127.0.0.1` 的受控 HTTP 服务，覆盖循环下载、最大并发、暂停/继续、失败累计、空响应退避、流量上限、共享带宽、保存/删除确认、重置确认/取消、重启恢复与存储不可用。无头应用的私有数据目录由 `tests/common/mod.rs` 指向临时目录；原生确认弹窗通过测试驱动的 `answer_dialog` 接口应答，而不是视图选择器。

自动化网络测试不对公共测速节点发起请求。`.github/workflows/verify.yml` 描述五平台构建矩阵；CI 配置存在不代表对应平台已经通过验收，发布前仍需检查真实运行、后台降级、存储重启恢复和图标显示。

## 验证状态

以下结果来自 Linux x86_64 主机（ops）上的实际执行，时间 2026-12-31；所有编译、测试、打包均在 `~/2dir/it-infra-tool-20261230/` 下以 `--offline --locked` 完成。

**自动化测试与静态检查（全部通过）**

- `cargo test --locked --all-targets --no-fail-fast`：**34 个测试通过**（21 单元 + 9 网络集成 + 4 无头 UI），0 失败。
- `cargo clippy --locked --all-targets -- -D warnings`：通过。
- `cargo fmt --all -- --check`：通过。
- 锁文件一致性：`--locked` 测试/静态检查通过，运行前后 `Cargo.lock` md5 不变（`1b9381ea…`）。

**已构建并实际运行的平台**

| 平台 | 构建 | 实际运行验证 |
|---|---|---|
| Web | ✓ `nsh package --target web`（5.9 MB，零警告） | ✓ 浏览器实测：默认页、地址增删与校验、1 MB 流量上限精确停止、保存/历史/删除、重置确认/取消、IndexedDB 刷新持久化、窄屏无横向溢出、键盘操作（Tab/Enter/Esc/Space/方向键）、失败提示无 JS 堆栈泄漏 |
| Linux | ✓ `nsh package --target linux`（GTK 4，需 `CC=clang`） | ✓ Xvfb 下启动截图，窗口 960×860，首次启动无存储错误 |
| Android | ✓ `nsh package --target android`（arm64-v8a + armeabi-v7a） | 仅构建，APK 图标已核对；未在设备/模拟器上运行 |

**未验证项**

- macOS / Windows / iOS：当前环境无法构建，CI 矩阵已配置但未触发。
- Android 运行时行为（后台降级、生命周期、存储重启恢复）。
- 内置测速地址（Cloudflare Speed / Cachefly）的真实公网测速：当前网络环境无法访问这两个节点，仅能验证失败状态与提示文案；真实测速需在可达网络下复测。

**已知小问题**

- NSH 生成的 Web `index.html` 为 `<html lang="en">`，与中文 UI 不符；NSH Rust API 未暴露 `lang` 配置（`<Head lang>` 为 TSX 专属），暂无法通过纯 Rust 修改。

## 平台边界

- Web 受 CORS、混合内容、浏览器缓存、站点配额及页面冻结策略限制，不通过代理绕过第三方限制。
- 后台开关不承诺无限后台下载。系统不能继续任务时，测速暂停并保留数据，中断时段不计入有效时长。
- 未保存的实时任务与统计不自动持久化；进程被系统结束后，仅恢复配置和主动保存的记录。
- 下载正文只用于计量，不持续写入本地；记录仅存于当前设备或当前浏览器站点。
- 项目图标唯一源文件为 `icons/it.svg` 和 `icons/it.png`；功能图标位于 `assets/icons/`，由项目自绘。
