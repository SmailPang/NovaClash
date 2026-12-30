# NovaClash

基于 **Kotlin Compose Multiplatform** + **官方 Miuix** 构建的跨平台网络代理客户端，覆盖 **Windows / macOS 桌面端（Rust Tauri v2 + 系统服务）** 与 **Android 原生端（VpnService）**，共享核心界面与业务逻辑，内核采用 **Mihomo (Clash.Meta)**。

## 主要特性

- **原生 Miuix 视觉与材质体系**：
  - 100% 采用官方 [Miuix](https://github.com/compose-miuix-ui/miuix) 组件，支持浅色 / 深色 / 跟随系统主题平滑切换、主题色、自定义背景图、背景/卡片不透明度与模糊度调节
  - 支持「液态玻璃」材质模式：桌面端支持无 / 标准；Android 端额外提供 **极致** 档（悬浮折射胶囊底栏 + 渐进模糊 `GlassTopAppBar` + 方向弹簧切换与 `NavDisplay` 二级页过渡动效）
- **实时概览仪表盘**：
  - 出口 IP、国家/地区国旗、住宅/机房与纯净度质量评估（支持隐匿 IP 显示）
  - 60fps 平滑上传/下载速率双曲线图、订阅流量与到期展示（桌面端额外提供软件与内核内存占用监控）
  - 规则 / 全局 / 直连模式切换；桌面端提供系统代理与虚拟网卡（TUN）独立控制
  - 实时连接、最近请求与 DNS 查询面板
- **代理与配置管理**：
  - 支持 URL 订阅导入、本地 YAML 导入以及扩展插件登录导入
  - 分组展开状态持久化、单节点与整组并发延迟测试（移动端双列、桌面宽屏三列）
  - 订阅热重载秒切换、桌面右键 / 手机长按按压处弹出编辑/更新/删除菜单、端口冲突自动避让
- **跨平台沙箱插件系统**：
  - 统一 `nova.*` Host SDK v1 权限白名单（`network.http`、`dns.txt`、`crypto`、`secret.store`、`profile.manage`、`config.transform`、`auth.webview` 等）
  - Windows 端内置 Boa JS 引擎，Android 端内置 Mozilla Rhino JS 引擎，同一份 `.zip` 插件包可在双端直接导入运行
  - 详见 [插件能力说明](docs/plugin-capabilities.md)
- **平台原生能力**：
  - **Windows 桌面端**：独立 Windows Service（`novaclash-service.exe`，免 UAC 开启 TUN）、单实例限制、关闭最小化到托盘、可选托盘轻量模式、开机自启与静默启动、支持 NSIS 安装版与 `.portable` 便携版
  - **macOS 桌面端**：独立 LaunchDaemon 系统服务（`novaclash-service`，授权后免重复提权开启 TUN）、`networksetup` 系统代理与恢复、`LaunchAgents` 开机自启、状态栏菜单与 Dock 唤起、支持 `.app` / `.dmg` 打包
  - **Android 原生端**：非 Root `VpnService` 整机代理（IPv4/IPv6 TUN + DNS 劫持）、原生系统返回手势与侧滑返回
  - **通用能力**：加密本地备份与 WebDAV 云端同步、后台日志捕获与一键导出诊断日志（自动脱敏）

## 技术栈

| 层级 | 技术 |
| --- | --- |
| 跨平台共享 UI | Kotlin 2.5.0 · Compose Multiplatform (`commonMain`) · Miuix `0.9.5-rc06` |
| Windows 桌面宿主 | Rust · Tauri v2 · `novaclash-service` Windows Service · Compose WasmJs |
| Android 原生宿主 | Native Android (`androidApp` + `composeApp:androidLibrary`) · `VpnService` · `miuix-nav` |
| 代理内核 | Mihomo（独立子进程 + 本地 Controller HTTP/WebSocket API） |
| 插件运行时 | Windows: Boa JS (`boa_engine` + `ring`) · Android: Mozilla Rhino 1.8.0 + JDK Crypto |

## 开发与构建

### 一、Windows 桌面端

#### 1. 环境准备

- **JDK 21**（用于 Gradle 与 Kotlin/WasmJs 构建）
- **Rust 工具链**（Stable MSVC）与 **Node.js / pnpm**
- **WebView2 Runtime**（Windows 10/11 通常已自带）

#### 2. 放置内核与地理数据库（本仓库不含大体积二进制）

下载对应版本的 [Mihomo](https://github.com/MetaCubeX/mihomo/releases) 与 [MetaCubeX Geodata](https://github.com/MetaCubeX/meta-rules-dat/releases)，放到 `src-tauri/resources/` 目录：

```text
src-tauri/resources/
├── mihomo.exe
├── geoip.metadb
└── GeoSite.dat
```

> 首次启动时，NovaClash 会自动将缺失或损坏的 `geoip.metadb` / `GeoSite.dat` 补齐到运行数据目录，确保无代理环境下也能秒启。

#### 3. 编译前端

```powershell
$env:JAVA_HOME = 'C:\Program Files\Eclipse Adoptium\jdk-21.0.13.10002-hotspot'
.\gradlew.bat syncDist --no-daemon
```

`syncDist` 会将 WasmJs 生产产物同步至 `dist/` 目录。

#### 4. 运行测试与打包

```powershell
# 安装前端 CLI 依赖
pnpm install

# 运行 Rust 单元测试并编译系统服务
cd src-tauri
cargo test --lib
cargo build --release --bin novaclash-service

# 构建 Windows NSIS 安装包
cd ..
pnpm tauri build --bundles nsis
```

如需制作便携版，将 `src-tauri/target/release/novaclash.exe`、`novaclash-service.exe`、`resources/` 目录以及一个空文件 `.portable` 放在同一文件夹下即可。

---

### 二、macOS 桌面端

#### 1. 环境准备

- **Xcode Command Line Tools**（`xcode-select --install`）
- **JDK 21**、**Rust 工具链** 与 **Node.js / pnpm**

#### 2. 放置内核与地理数据库

下载对应架构的 `mihomo-darwin-arm64` 或 `mihomo-darwin-amd64`（解压重命名为 `mihomo` 并赋予可执行权限）以及 `geoip.metadb`、`GeoSite.dat`，放到 `src-tauri/resources/` 目录：

```text
src-tauri/resources/
├── mihomo
├── geoip.metadb
└── GeoSite.dat
```

#### 3. 开发调试与打包

```bash
# 安装前端 CLI 依赖
pnpm install

# 编译前端并运行 Rust 单测与系统服务
./gradlew syncDist --no-daemon
cd src-tauri
cargo test --lib
cargo build --release --bin novaclash-service
cp target/release/novaclash-service resources/novaclash-service

# 启动开发版或构建 macOS .app / .dmg
cd ..
pnpm tauri dev
# pnpm tauri build
```

---

### 三、Android 端

#### 1. 环境准备

- **JDK 21**
- **Android SDK**（`compileSdk = 37`，`minSdk = 26`，配置 `ANDROID_HOME`）

#### 2. 放置内核与地理数据库

下载静态编译的 `mihomo-linux-arm64`（解压重命名为 `libmihomo.so`）以及 `geoip.metadb`、`GeoSite.dat`，放置到以下目录（均已加入 `.gitignore`）：

```text
androidApp/src/main/
├── jniLibs/arm64-v8a/
│   └── libmihomo.so
└── assets/
    ├── geoip.metadb
    └── GeoSite.dat
```

#### 3. 构建 APK

```powershell
$env:JAVA_HOME = 'C:\Program Files\Eclipse Adoptium\jdk-21.0.13.10002-hotspot'
$env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"
.\gradlew.bat :androidApp:assembleDebug --no-daemon
```

构建产物位于 `androidApp/build/outputs/apk/debug/androidApp-debug.apk`。

## 开源许可证与合规说明

- **NovaClash 本体源码**采用 **[MIT License](LICENSE)** 开源，允许自由使用、修改与闭源二次开发。
- **Mihomo 内核边界说明**：NovaClash 不修改也不链接 Mihomo 的源码，仅通过操作系统启动独立 `mihomo` 子进程并经本地 HTTP/WebSocket API 通信。预编译发布包中随附的 `mihomo.exe`（Windows）与 `libmihomo.so`（Android）属于独立可执行文件，遵循上游 **[MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)** 的 **GPL-3.0** 许可证。
- 完整的第三方组件与字体许可声明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 免责声明

本项目仅作为网络调试与代理客户端工具提供，不提供任何代理节点、订阅或网络服务。请使用者遵守所在国家及地区的法律法规，一切因使用本软件产生的后果由使用者自行承担。
