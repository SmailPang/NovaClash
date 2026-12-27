# NovaClash

基于 **Kotlin Compose Multiplatform (WasmJs)** + **官方 Miuix** 与 **Rust Tauri v2** 构建的现代化 Windows 桌面代理客户端，内核采用 **Mihomo (Clash.Meta)**。

## 主要特性

- **原生 Miuix 视觉体验**：100% 采用官方 [Miuix](https://github.com/compose-miuix-ui/miuix) 组件，支持浅色 / 深色 / 跟随系统主题平滑切换、主题色、自定义背景图与模糊度调节，以及「液态玻璃」材质模式。
- **实时概览仪表盘**：
  - 出口 IP、国家/地区国旗、住宅/机房与纯净度质量评估（支持隐匿 IP 显示）
  - 60fps 平滑上传/下载速率双曲线图、内存占用监控、订阅流量与到期展示
  - 规则 / 全局 / 直连模式切换，系统代理与虚拟网卡（TUN）独立控制
  - 实时连接、最近请求与 DNS 查询面板
- **代理与配置管理**：
  - 支持 URL 订阅导入、本地 YAML 导入以及扩展插件导入
  - 分组展开状态持久化、单节点与整组并发延迟测试
  - 订阅热重载秒切换、右键菜单编辑/更新/删除、端口冲突自动避让
- **沙箱插件系统**：
  - 内置 Boa JavaScript 引擎与权限白名单（`network.http`、`crypto`、`secret.store`、`profile.manage`、`auth.webview` 等）
  - 详见 [插件能力说明](docs/plugin-capabilities.md)
- **实用桌面能力**：
  - 单实例限制（重复启动自动拉起已有窗口）、关闭最小化到托盘、开机自启与静默启动
  - 加密本地备份与 WebDAV 云端同步
  - 后台日志捕获与一键导出诊断日志（含内核标准输出与自动敏感信息脱敏）
  - 支持 NSIS 安装版与 `.portable` 便携版（数据独立存放在同目录 `data/`）

## 技术栈

| 层级 | 技术 |
| --- | --- |
| 前端 UI | Kotlin 2.5.0 · Compose Multiplatform (WasmJs) · Miuix `0.9.5-rc06` |
| 桌面宿主 | Rust · Tauri v2 (`tauri-plugin-single-instance`, `tauri-plugin-global-shortcut`, `tauri-plugin-opener`) |
| 代理内核 | Mihomo（独立子进程 + 本地 Controller HTTP/WebSocket API） |
| 插件运行时 | Boa JS Engine (`boa_engine`) · `ring` · `crypto_box` |

## 开发与构建（Windows）

### 1. 环境准备

- **JDK 21**（用于 Gradle 与 Kotlin/WasmJs 构建）
- **Rust 工具链**（Stable MSVC）与 **Node.js / pnpm**
- **WebView2 Runtime**（Windows 10/11 通常已自带）

### 2. 放置内核与地理数据库（本仓库不含大体积二进制）

下载对应版本的 [Mihomo](https://github.com/MetaCubeX/mihomo/releases) 与 [MetaCubeX Geodata](https://github.com/MetaCubeX/meta-rules-dat/releases)，放到 `src-tauri/resources/` 目录：

```text
src-tauri/resources/
├── mihomo.exe
├── geoip.metadb
└── GeoSite.dat
```

> 首次启动时，NovaClash 会自动将缺失或损坏的 `geoip.metadb` / `GeoSite.dat` 补齐到运行数据目录，确保无代理环境下也能秒启。

### 3. 编译前端

```powershell
$env:JAVA_HOME = 'C:\Program Files\Eclipse Adoptium\jdk-21.0.13.10002-hotspot'
.\gradlew.bat syncDist --no-daemon
```

`syncDist` 会将 WasmJs 生产产物同步至 `dist/` 目录。

### 4. 运行测试与打包

```powershell
# 安装前端 CLI 依赖
pnpm install

# 运行 Rust 单元测试
cd src-tauri
cargo test --lib

# 构建 Windows NSIS 安装包
cd ..
pnpm tauri build --bundles nsis
```

如需制作便携版，将 `src-tauri/target/release/novaclash.exe`、`resources/` 目录以及一个空文件 `.portable` 放在同一文件夹下即可。

## 开源许可证与合规说明

- **NovaClash 本体源码**采用 **[MIT License](LICENSE)** 开源，允许自由使用、修改与闭源二次开发。
- **Mihomo 内核边界说明**：NovaClash 不修改也不链接 Mihomo 的源码，仅通过操作系统启动独立 `mihomo` 子进程并经本地 HTTP/WebSocket API 通信。预编译发布包中随附的 `mihomo.exe` 属于独立可执行文件，遵循上游 **[MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)** 的 **GPL-3.0** 许可证。
- 完整的第三方组件与字体许可声明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 免责声明

本项目仅作为网络调试与代理客户端工具提供，不提供任何代理节点、订阅或网络服务。请使用者遵守所在国家及地区的法律法规，一切因使用本软件产生的后果由使用者自行承担。
