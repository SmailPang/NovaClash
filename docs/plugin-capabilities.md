# NovaClash 插件系统 SDK 规范与能力文档（v1.0 定稿）

> 本文档为 NovaClash 插件系统 **v1.0 正式规范**，已落地 **P0（YAML 合并覆写）** 与 **P1（`.zip` 清单包、QuickJS/Boa 沙箱 JS 宿主、DPAPI 加密凭据、「插件导入」二级菜单与声明式 Miuix 登录表单）**。

## 一、总体架构

NovaClash 插件宿主运行在 Rust 原生后端（Tauri v2），**绝不向前端注入可执行 UI 代码**。插件只提供声明式菜单/表单配置与沙箱化 JS 胶水脚本，界面渲染、网络/密码学原语、加密存储与内核生命周期全部由宿主统一托管。

```mermaid
flowchart LR
    P["插件包 (.zip: plugin.json + main.js / .yaml)"] --> H["Plugin Host (清单校验与权限检查)"]
    H --> JS["Boa JS 沙箱 (循环/递归限流 + 超时)"]
    JS --> SDK["nova.* 原生宿主 SDK (HTTP / DNS / Crypto / YAML / DPAPI Secret)"]
    SDK --> C["配置流水线 (Merge / onConfigBuild)"]
    SDK --> S["受管配置库 (Subscription + DPAPI Token)"]
    H --> U["配置页「+ → 插件导入」二级菜单 & Miuix WindowDialog 表单"]
    C --> K["Mihomo 内核 (config.yaml)"]
```

---

## 二、包格式与目录结构

### 1. 扩展插件包（`.zip`，推荐）

```text
my-plugin.zip
├── plugin.json          # 必须：清单文件（可位于根目录或单层子目录下）
└── main.js              # 必须：JS 入口脚本（路径由 entry 字段指定）
```

### 2. 纯覆写插件（`.yaml` / `.yml`）

直接导入单个 YAML 文件，作为 `yaml-merge` 插件在配置构建阶段按受保护键白名单合并。

---

## 三、`plugin.json` v1.0 清单规范

```json
{
  "id": "com.example.provider",
  "name": "示例服务商",
  "version": "1.0.0",
  "apiVersion": 1,
  "author": "Community",
  "description": "通过账号密码登录并同步 Mihomo 订阅配置。",
  "entry": "main.js",
  "permissions": [
    "network.http",
    "dns.txt",
    "crypto",
    "secret.store",
    "profile.manage"
  ],
  "allowedHosts": [
    "*.provider.example",
    "live.xn--fiqs8s96v5tnx40a.net",
    "info.xn--blqv68cix3a.com"
  ],
  "hooks": [
    "onLogin",
    "onRefresh"
  ],
  "profileSource": {
    "menuTitle": "示例服务商",
    "menuSummary": "使用账号密码登录并导入配置",
    "dialogTitle": "登录示例服务商",
    "submitLabel": "登录并导入",
    "fields": [
      {
        "key": "email",
        "label": "邮箱",
        "placeholder": "user@example.com",
        "kind": "text",
        "required": true,
        "default": ""
      },
      {
        "key": "password",
        "label": "密码",
        "placeholder": "请输入密码",
        "kind": "password",
        "required": true,
        "default": ""
      }
    ]
  }
}
```

### 字段说明

- `apiVersion`：固定为 `1`。
- `id`：1–80 字符，仅允许 `[a-zA-Z0-9._-]`；重复导入相同 `id` 会原地升级并保留已关联配置与加密凭据。
- `entry`：相对路径（`.js` / `.mjs`），禁止 `..`、前导斜杠或盘符。
- `permissions`：允许申请的权限白名单：
  - `network.http`：允许调用 `nova.http.request`
  - `dns.txt`：允许调用 `nova.dns.resolveTxt`
  - `crypto`：允许调用 `nova.crypto.*`
  - `secret.store`：允许调用 `nova.secret.*`（按插件隔离的 Windows DPAPI 加密存储）
  - `profile.manage`：允许通过 `onLogin` / `onRefresh` 创建和更新受管配置
  - `config.transform`：允许通过 `onConfigBuild` 在生成配置时改写 YAML
- `allowedHosts`（可选）：限制 `nova.http.request` 可访问的域名；支持精确匹配与 `*.example.com` 通配；留空则允许任意 `http(s)` 域名。
- `profileSource`（可选）：声明后，插件会在配置页右下角 `+` 号菜单中**始终收纳于「插件导入」二级菜单下**（无论安装了 1 个还是多个源插件）。
  - `fields[].kind` 支持 `"text"`、`"password"`（自动遮罩与明文切换按钮）、`"url"`。
  - `editDialog`（可选，v1.1）：自定义右键「编辑」弹窗的标题、提交按钮文案与表单字段 `{ title, submitLabel, fields }`；提交时若插件同时声明 `onEdit` 钩子则回调脚本，否则直接更新配置名称。

---

## 四、`nova` JS 宿主 SDK v1.0 API

### 1. 网络请求：`nova.http.request(opts)`（需 `network.http`）

```js
const resp = nova.http.request({
  method: "POST",           // 默认 "GET"
  url: "https://...",
  headers: { "User-Agent": "OK-Client", "app": "1.4.8" },
  body: JSON.stringify({ ... }), // 可选字符串
  timeoutMs: 15000,         // 1000..45000，默认 15000
  redirect: false,          // 默认 true；设为 false 禁用自动重定向
  proxy: "direct"           // "direct"（默认）| "core" | "system"
});
// 返回：{ status: number, headers: Record<string, string>(小写键名), body: string }
```

响应体上限 12 MiB，不共享浏览器 Cookie。

### 2. DNS TXT 查询：`nova.dns.resolveTxt(domain)`（需 `dns.txt`）

通过 DoH（阿里 DNS / Cloudflare DNS JSON）查询最多 16 条 TXT 记录，返回 `string[]`。

### 3. 原生密码学与编解码：`nova.crypto`（需 `crypto`）

所有二进制参数与返回值均使用标准 **Base64 字符串**传输（UTF-8 文本函数除外）：

| 方法 | 说明 |
| --- | --- |
| `sha256Hex(utf8)` | 计算 UTF-8 字符串的 SHA-256 小写十六进制摘要 |
| `sha256Base64(b64Bytes)` | 计算字节的 SHA-256 并返回 Base64 |
| `hmacSha256(keyB64, dataB64)` | HMAC-SHA256 |
| `hkdfSha256(ikmB64, saltB64OrNull, infoUtf8, outLen)` | HKDF-SHA256（空 salt 默认 32 字节全 0，`outLen` 1..256） |
| `aes256GcmDecrypt(keyB64, nonceB64, ctB64, tagB64, aadUtf8OrNull)` | AES-256-GCM 解密，返回明文 Base64 |
| `aes256GcmEncrypt(keyB64, nonceB64, ptB64, aadUtf8OrNull)` | AES-256-GCM 加密，返回 `{ ciphertext, tag }`（Base64） |
| `ed25519Verify(pubkeyB64, msgB64, sigB64)` | Ed25519 验签，返回 `boolean` |
| `base64Encode(utf8)` / `base64Decode(b64)` | 标准 Base64 ↔ UTF-8 文本 |
| `base64DecodeStrict(b64)` | 严格标准 Base64 校验解码，返回字节 Base64 |
| `base64UrlEncode(b64Bytes)` / `base64UrlDecode(b64url)` | 无填充 Base64URL ↔ 字节 Base64 |
| `utf8ToBytes(str)` / `bytesToUtf8(b64Bytes)` | UTF-8 文本 ↔ 字节 Base64（严格 UTF-8） |
| `inflateRaw(b64Bytes, maxBytes?)` | Raw DEFLATE 解压，默认上限 64 KiB，最高 4 MiB |
| `randomBytes(len)` | CSPRNG 随机字节（1..1024），返回 Base64 |

### 4. YAML 工具：`nova.yaml`

- `nova.yaml.parse(yamlStr)` → JS 对象
- `nova.yaml.stringify(obj)` → YAML 字符串

### 5. 加密凭据存储：`nova.secret`（需 `secret.store`）

- `nova.secret.get(key)` → `string | null`
- `nova.secret.set(key, value)` → `void`
- `nova.secret.delete(key)` → `void`

在 Windows 下使用 **DPAPI（`CryptProtectData`）** 按插件独立加密落盘；建议账号相关键使用 `account:<accountId>:<field>` 命名，删除配置卡片时宿主会自动清理对应前缀的凭据。

### 6. 设备标识与日志

- `nova.device.id()` → 基于本机标识与插件 `id` 派生的 64 位小写 hex 匿名设备 ID（不暴露系统原始 GUID 或 SID）。
- `nova.log(msg)` → 输出脱敏调试日志至宿主 stderr。

---

## 五、生命周期钩子签名

### 1. `onLogin(form, ctx)`（需 `profile.manage`）

用户提交 Miuix 登录表单后调用，`form` 为 `{ [field.key]: string }`，`ctx` 为 `{ pluginId, manifestId, version, mixedPort }`。返回：

```json
{
  "name": "示例服务商",
  "accountId": "user@example.com",
  "yaml": "proxies:\n  - ...",
  "upload": 99060082,
  "download": 3148480118,
  "total": 96636764160,
  "expire": 1799540481
}
```

### 2. `onRefresh(accountId, ctx)`（需 `profile.manage`）

用户右键配置卡片点击「更新订阅」或触发定时更新时调用，返回结构与 `onLogin` 相同（`name` 可省略以保留用户自定义名称）。

### 3. `onConfigBuild(config, ctx)`（需 `config.transform`）

每次生成 `config.yaml` 时调用，接收不含受保护键的 YAML 对象，返回修改后的对象；宿主会再次过滤所有受保护内核键。异常或超时时自动忽略并保留原配置。

---

## 六、安全边界

1. **受保护内核键不可覆盖**：`external-controller*`、`secret`、`authentication`、`mixed-port`、`port`、`socks-port`、`redir-port`、`tproxy-port`、`tun`、`allow-lan`、`bind-address`、`lan-allowed-ips`、`lan-disallowed-ips`、`listeners`、`mode`、`log-level`。
2. **沙箱限流**：Boa JS 引擎启用循环次数上限（`onLogin`/`onRefresh`: 2,000,000，`onConfigBuild`: 500,000）、递归深度上限（128）以及异步执行超时（登录/刷新 60 秒）。
3. **无文件系统/进程权限**：插件脚本无法直接读写磁盘、注册表、环境变量或启动外部可执行文件。

---

## 七、落地进度

| 阶段 | 状态 | 内容 |
| --- | --- | --- |
| **P0** | 已完成 | `plugins.rs` 基础管理、`yaml-merge` 覆写插件、`插件` 页面导入/启停/删除。 |
| **P1** | 已完成 | `.zip` 清单包、`Boa` JS 沙箱宿主、完整 `nova.*` SDK（HTTP / DNS TXT / Crypto / YAML / DPAPI Secret / Device ID）、配置页「插件导入」二级菜单与 Miuix 登录弹窗、受管配置更新与凭据清理、`onConfigBuild` 钩子。 |
| **P2** | 规划中 | 解锁检测扩展、Wi-Fi/网络切换自动化、Webhook 告警、主题与国旗图标包、托盘自定义动作。 |
| **P3** | 规划中 | 概览页自定义 Miuix 声明式卡片、侧边栏自定义工具页、前台进程联动切节点。 |
