# NovaClash 插件开发文档与 Host SDK 规范（v1）

本文档面向插件开发者，完整说明 NovaClash 跨平台插件系统的架构设计、包格式、`plugin.json` 清单规范、`nova.*` Host SDK API、生命周期钩子、双端兼容性矩阵、安全边界与完整开发示例。

---

## 一、架构总览

NovaClash 插件运行在各端原生宿主的 **JS 沙箱** 中，**不向前端注入任何可执行 UI 代码**：

- **界面由宿主托管**：插件只需在 `plugin.json` 中以声明式 JSON 描述菜单入口、登录表单和编辑弹窗，宿主自动使用官方 Miuix 组件渲染。
- **能力由 `nova.*` SDK 提供**：所有网络请求、DNS 查询、密码学运算、YAML 解析与加密存储均由宿主原生实现并受权限白名单管控。
- **跨平台运行**：
  - **Windows 桌面端**：Rust Tauri v2 + **Boa JS 引擎** + `ring` / `crypto_box` 原生密码学 + Windows DPAPI 加密存储。
  - **Android 原生端**：Kotlin + **Mozilla Rhino 1.8.0** + JDK Crypto + 应用私有加密隔离存储。

```mermaid
flowchart LR
    P["插件包 (.zip / .yaml)"] --> H["宿主清单校验 & 权限白名单"]
    H --> JS["JS 沙箱 (Windows: Boa / Android: Rhino)"]
    JS --> SDK["nova.* 原生宿主 SDK"]
    SDK --> S["受管配置库 & 隔离凭据存储"]
    SDK --> C["Mihomo 配置合并流水线"]
    H --> UI["配置页「+ → 插件导入」二级菜单 & Miuix 表单"]
    C --> K["Mihomo 内核 (config.yaml)"]
```

---

## 二、插件类型与打包规范

NovaClash 支持两类插件，均在应用「插件」页点击右下角 `+` 导入：

### 1. JS 扩展插件包（`.zip`，推荐）

用于对接自定义订阅源（账号密码登录、Token 刷新、加密订阅解密、OAuth 弹窗登录）或动态改写运行配置。

目录结构：

```text
my-provider-plugin.zip
├── plugin.json          # 必须：UTF-8 编码清单文件（≤ 256 KiB）
└── main.js              # 必须：UTF-8 入口脚本，路径由 entry 指定（≤ 4 MiB）
```

> - `plugin.json` 允许位于 ZIP 根目录，或单层子目录（如 `my-plugin/plugin.json`）下；入口脚本相对该目录解析。
> - 整个插件包体积上限为 **32 MB**。
> - 重复导入相同 `plugin.json -> id` 的插件包会自动**原地升级**，保留已启用状态、已关联的订阅配置以及加密凭据。

### 2. YAML 合并插件（`.yaml` / `.yml`）

纯静态配置覆写插件。启用后会在内核启动构建 `config.yaml` 时自动合并到最终配置中（受保护内核键会被宿主自动剥离，详见第六节）。

---

## 三、`plugin.json` 清单规范

### 完整示例

```json
{
  "id": "com.example.provider",
  "name": "示例专线",
  "version": "1.0.0",
  "apiVersion": 1,
  "author": "YourName",
  "description": "使用账号密码登录并自动同步 Mihomo 订阅配置。",
  "entry": "main.js",
  "permissions": [
    "network.http",
    "dns.txt",
    "crypto",
    "secret.store",
    "profile.manage"
  ],
  "allowedHosts": [
    "api.example.com",
    "*.example-cdn.net"
  ],
  "hooks": [
    "onLogin",
    "onRefresh",
    "onEdit"
  ],
  "profileSource": {
    "menuTitle": "示例专线",
    "menuSummary": "使用账号密码登录并导入配置",
    "dialogTitle": "登录示例专线",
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
    ],
    "editDialog": {
      "title": "编辑示例专线配置",
      "submitLabel": "保存",
      "fields": [
        {
          "key": "name",
          "label": "配置名称",
          "placeholder": "示例专线",
          "kind": "text",
          "required": true,
          "default": ""
        }
      ]
    }
  }
}
```

### 顶层字段说明

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `id` | `string` | 是 | 全局唯一插件 ID，长度 1–80，仅允许 `[a-zA-Z0-9._-]`（推荐反向域名如 `com.author.name`） |
| `name` | `string` | 是 | 插件展示名称（1–80 字符） |
| `version` | `string` | 否 | 语义化版本号，默认 `"1.0.0"` |
| `apiVersion` | `number` | 是 | 固定填 `1` |
| `author` | `string` | 否 | 作者名 |
| `description` | `string` | 否 | 插件简介，显示在「插件」页面 |
| `entry` | `string` | 是 | 入口脚本相对路径（`.js` / `.mjs`），禁止 `..`、前导 `/` 或 `\`、盘符 `:` |
| `permissions` | `string[]` | 否 | 申请的权限白名单，未声明对应权限时调用 SDK 会直接报错 |
| `allowedHosts` | `string[]` | 否 | 限制 `nova.http.request` 与 `nova.auth.webLogin` 可访问的域名；支持精确匹配和 `*.domain.com` 通配；留空表示允许任意 `http(s)` 域名 |
| `hooks` | `string[]` | 否 | 声明插件实现的生命周期钩子，如 `["onLogin", "onRefresh", "onEdit", "onConfigBuild"]` |
| `profileSource` | `object` | 否 | 声明后会在配置页 `+ → 插件导入` 二级菜单中注册入口 |

### 权限白名单（`permissions`）

| 权限名 | 允许调用的能力 | Windows | Android |
| --- | --- | :---: | :---: |
| `network.http` | `nova.http.request(opts)` | ✅ | ✅ |
| `dns.txt` | `nova.dns.resolveTxt(domain)` | ✅ | ✅ |
| `crypto` | `nova.crypto.*` 密码学与编解码原语 | ✅ | ✅（部分非对称仅 Win） |
| `secret.store` | `nova.secret.get/set/delete` 隔离凭据存储 | ✅ | ✅ |
| `profile.manage` | `onLogin` / `onRefresh` / `onEdit` 受管订阅 | ✅ | ✅ |
| `config.transform` | `onConfigBuild` 动态改写运行配置 | ✅ | 规划中 |
| `auth.webview` | `nova.auth.webLogin(opts)` 弹窗登录 | ✅ | 规划中 |

### `profileSource` 与表单字段（`PluginFormField`）

- `menuTitle`（必填）：在「插件导入」二级菜单中显示的标题。
- `menuSummary`（可选）：菜单项副标题说明。
- `dialogTitle`（可选）：点击后弹出的 Miuix 登录弹窗标题。
- `submitLabel`（可选）：提交按钮文案（默认「登录并导入」）。
- `fields`（可选）：登录弹窗表单字段数组，每项包含：
  - `key`（必填）：提交到 `onLogin(form, ctx)` 时的键名。
  - `label`（必填）：输入框标签。
  - `placeholder`（可选）：占位提示文案。
  - `kind`（可选）：`"text"`（默认）| `"password"`（自动遮罩并带显隐切换按钮）| `"url"`。
  - `required`（可选）：是否必填（`boolean`）。
  - `default`（可选）：默认值字符串。
- `editDialog`（可选）：自定义右键/长按受管配置卡片点击「编辑」时弹出的弹窗 `{ title, submitLabel, fields }`。
  - 当插件同时在 `hooks` 中声明 `onEdit` 时，提交会调用脚本的 `onEdit(payload, ctx)`；
  - 若未声明 `onEdit`，宿主会直接将 `form.name` 应用为新的配置名称。

---

## 四、`nova.*` Host SDK API 参考

宿主会在全局对象上注入只读的 `nova` 命名空间。**所有 `nova.*` 方法均为同步调用**，直接返回结果或抛出异常，无需 `await`（兼容 Windows Boa 与 Android Rhino）。

### 1. 网络请求：`nova.http.request(opts)`

需要权限：`network.http`（并受 `allowedHosts` 限制）。

```js
var resp = nova.http.request({
  method: "POST",                 // 可选，默认 "GET"（支持 GET/POST/PUT/PATCH/DELETE/HEAD 等）
  url: "https://api.example.com/login",
  headers: {
    "Content-Type": "application/json",
    "User-Agent": "MyClient/1.0"
  },
  body: JSON.stringify({ email: "a@b.com", password: "123" }), // 可选字符串
  timeoutMs: 15000,               // 可选，范围 1000..45000，默认 15000
  redirect: true,                 // 可选，默认 true；设为 false 禁用自动重定向（最多跟随 10 跳）
  proxy: "direct"                 // 可选："direct"（默认直连）| "core"（走本地 Mihomo 代理端口）| "system"（仅 Windows）
});
// 返回值：
// {
//   status: 200,
//   headers: { "content-type": "application/json", ... }, // 所有响应头键名自动转为小写，多值以 ", " 拼接
//   body: "{...}"
// }
```

> 限制：仅允许 `http://` 与 `https://`；响应体上限 **12 MiB**；不共享系统浏览器 Cookie。

### 2. DNS TXT 查询：`nova.dns.resolveTxt(domain)`

需要权限：`dns.txt`。

```js
var records = nova.dns.resolveTxt("config.example.com");
// 返回 string[]（最多 16 条 TXT 记录，依次通过阿里 DoH 223.5.5.5 与 Cloudflare DoH 查询）
```

### 3. 密码学与编解码：`nova.crypto.*`

需要权限：`crypto`。

> **二进制数据约定**：除明确标明 `utf8` 的方法外，所有二进制入参和返回值均使用 **标准 Base64 字符串** 表示，避免 JS 引擎间 `Uint8Array` 桥接差异。

| 方法签名 | 说明 | 返回值 | Windows | Android |
| --- | --- | --- | :---: | :---: |
| `sha256Hex(utf8)` | UTF-8 字符串的 SHA-256 小写十六进制摘要 | `string` | ✅ | ✅ |
| `sha256Base64(b64Bytes)` | 字节的 SHA-256 摘要 | `string` (Base64) | ✅ | ✅ |
| `hmacSha256(keyB64, dataB64)` | HMAC-SHA256 | `string` (Base64) | ✅ | ✅ |
| `hkdfSha256(ikmB64, saltB64OrNull, infoUtf8, outLen)` | HKDF-SHA256（`salt` 为 `null` 时默认 32 字节全 0，`outLen` 1..256） | `string` (Base64) | ✅ | ✅ |
| `aes256GcmDecrypt(keyB64, nonceB64, ctB64, tagB64, aadUtf8OrNull)` | AES-256-GCM 解密（key 32B / nonce 12B / tag 16B） | `string` (明文 Base64) | ✅ | ✅ |
| `aes256GcmEncrypt(keyB64, nonceB64, ptB64, aadUtf8OrNull)` | AES-256-GCM 加密 | `{ ciphertext, tag }` (Base64) | ✅ | ✅ |
| `base64Encode(utf8)` | UTF-8 文本编码为标准 Base64 | `string` | ✅ | ✅ |
| `base64Decode(b64)` | 标准 Base64 解码为 UTF-8 文本 | `string` | ✅ | ✅ |
| `base64DecodeStrict(b64)` | 严格规范 Base64 校验解码 | `string` (Base64) | ✅ | ✅ |
| `base64UrlEncode(b64Bytes)` | 字节 Base64 转为无填充 Base64URL | `string` | ✅ | ✅ |
| `base64UrlDecode(b64url)` | 无填充 Base64URL 转为标准字节 Base64 | `string` | ✅ | ✅ |
| `utf8ToBytes(str)` | UTF-8 字符串转字节 Base64 | `string` (Base64) | ✅ | ✅ |
| `bytesToUtf8(b64Bytes)` | 字节 Base64 转 UTF-8 字符串 | `string` | ✅ | ✅ |
| `inflateRaw(b64Bytes, maxBytes?)` | Raw DEFLATE 解压（默认上限 64 KiB，最高 4 MiB） | `string` (Base64) | ✅ | ✅ |
| `randomBytes(len)` | 密码学安全随机字节（1..1024） | `string` (Base64) | ✅ | ✅ |
| `ed25519Verify(pubkeyB64, msgB64, sigB64)` | Ed25519 验签 | `boolean` | ✅ | ❌ |
| `ecdsaP256Generate()` | 生成 P-256 ECDSA 密钥对 | `{ pkcs8, publicKey }` (Base64) | ✅ | ❌ |
| `ecdsaP256Sign(pkcs8B64, msgB64)` | P-256 ECDSA 签名 | `string` (Base64) | ✅ | ❌ |
| `x25519Generate()` | 生成 X25519 密钥对 | `{ secretKey, publicKey }` (Base64) | ✅ | ❌ |
| `sealedBoxOpen(secretKeyB64, ciphertextB64)` | NaCl CryptoBox SealedBox 解密 | `string` (明文 Base64) | ✅ | ❌ |

### 4. YAML 工具：`nova.yaml.*`

无需额外权限。

- `nova.yaml.parse(yamlStr)` → 返回解析后的 JS 对象 / 数组。
- `nova.yaml.stringify(obj)` → 返回标准块状 YAML 字符串。

### 5. 隔离凭据存储：`nova.secret.*`

需要权限：`secret.store`。

- `nova.secret.get(key)` → `string | null`
- `nova.secret.set(key, value)` → `void`
- `nova.secret.delete(key)` → `void`

> - 存储按插件实例完全隔离：Windows 端使用 **DPAPI (`CryptProtectData`)** 加密落盘；Android 端存储在应用私有隔离区。
> - **命名建议**：账号关联凭据请统一使用 `account:<accountId>:<field>` 命名（例如 `account:user@example.com:token`）。当用户删除对应订阅卡片时，宿主会自动清理该 `account:<accountId>:` 前缀下的全部凭据。

### 6. 设备标识与日志：`nova.device` / `nova.log`

无需额外权限。

- `nova.device.id()` → 返回 64 位小写十六进制匿名设备 ID（由本机种子与插件 `manifestId` 经 SHA-256 派生，不暴露系统原始硬件 ID，卸载重装插件前保持稳定）。
- `nova.log(msg)` → 写入宿主日志（Windows 输出到 stderr，Android 写入应用诊断日志缓冲区，自动脱敏并截断至 500 字符）。

### 7. WebView 登录弹窗：`nova.auth.webLogin(opts)`（仅 Windows）

需要权限：`auth.webview`（目标域名同样受 `allowedHosts` 限制）。

```js
var res = nova.auth.webLogin({
  url: "https://provider.example/oauth/login",
  callbackScheme: "myprovider://callback", // 必填：拦截到该前缀的跳转时自动关闭窗口并返回完整 URL
  title: "登录示例服务商",                  // 可选，默认 "登录"
  width: 520,                              // 可选，360..1280，默认 520
  height: 720,                             // 可选，420..1000，默认 720
  timeoutMs: 300000                        // 可选，15000..300000，默认 300000
});
// 返回：{ url: "myprovider://callback?token=..." }
```

> 声明了 `auth.webview` 权限的插件，`onLogin` 超时上限自动由 60 秒放宽至 360 秒。

---

## 五、生命周期钩子（Hooks）

在入口脚本中定义全局函数，并在 `plugin.json` 的 `hooks` 数组中声明。

所有钩子的第二个参数 `ctx` 均为上下文对象：

```json
{
  "pluginId": "宿主内部分配的 UUID",
  "manifestId": "plugin.json 中的 id",
  "version": "1.0.0",
  "mixedPort": 7890
}
```

### 1. `onLogin(form, ctx)`（需 `profile.manage`）

用户在「配置 → `+` → 插件导入」提交表单时触发。

- `form`：`{ [field.key]: string }`，对应 `profileSource.fields`。
- **返回值**（JSON 对象）：

```json
{
  "name": "示例专线",
  "accountId": "user@example.com",
  "yaml": "proxies:\n  - name: HK-01\n    type: ss\n    ...\nproxy-groups:\n  - name: Proxy\n    type: select\n    proxies: [HK-01]\nrules:\n  - MATCH,Proxy\n",
  "upload": 1073741824,
  "download": 5368709120,
  "total": 107374182400,
  "expire": 1799540481
}
```

| 返回字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `yaml` | `string` | 是 | 有效的 Clash / Mihomo YAML 配置文本 |
| `name` | `string` | 否 | 订阅卡片显示名称，默认取插件 `name` |
| `accountId` | `string` | 否 | 账号唯一标识；相同 `(pluginId, accountId)` 重复登录会更新已有卡片而非重复创建 |
| `upload` / `download` / `total` | `number` | 否 | 已用上传 / 已用下载 / 总流量（字节） |
| `expire` | `number` | 否 | 到期时间 Unix 秒级时间戳（`0` 表示长期有效） |

### 2. `onRefresh(accountId, ctx)`（需 `profile.manage`）

用户点击「更新订阅」或触发定时自动更新时调用。

- `accountId`：`string`，即 `onLogin` 返回的 `accountId`。
- **返回值**：与 `onLogin` 相同（`name` 可省略，宿主会保留用户已设置的配置名称）。

### 3. `onEdit(payload, ctx)`（可选，需 `profile.manage`）

当 `profileSource.editDialog` 已配置且 `hooks` 包含 `"onEdit"` 时，用户在编辑弹窗提交后触发。

- `payload`：`{ id, accountId, name, form }`。
- **返回值**：`{ name?, yaml?, upload?, download?, total?, expire? }`（只返回 `name` 时仅改名，若同时返回 `yaml` 则同步更新配置内容）。

### 4. `onConfigBuild(config, ctx)`（仅 Windows，需 `config.transform`）

每次内核生成最终运行配置 `config.yaml` 时调用。

- `config`：已剥离受保护内核键的配置对象。
- **返回值**：修改后的配置对象。若抛出异常或执行超时，宿主会自动跳过该插件并保留原配置，不影响内核启动。

---

## 六、安全边界与执行限制

1. **受保护内核键强制隔离**：无论 `yaml-merge` 插件还是 `onConfigBuild` 钩子，都**无法覆写**以下宿主托管的内核关键字段：
   - `external-controller` / `external-controller-unix` / `external-controller-pipe` / `external-controller-tls` / `secret` / `authentication`
   - `mixed-port` / `port` / `socks-port` / `redir-port` / `tproxy-port` / `listeners`
   - `tun` / `allow-lan` / `bind-address` / `lan-allowed-ips` / `lan-disallowed-ips`
   - `mode` / `log-level`
2. **沙箱资源限流**（Windows Boa）：
   - 循环迭代上限：`onLogin` / `onRefresh` 为 `2,000,000` 次，`onConfigBuild` 为 `500,000` 次。
   - 递归深度上限：`128`。
   - 执行超时：普通登录/刷新 `60s`，含 `auth.webview` 的登录 `360s`。
3. **无宿主机系统访问**：脚本无法读写磁盘文件、环境变量、注册表或启动外部进程。

---

## 七、双端（Windows + Android）兼容开发建议

如果想让同一个 `.zip` 插件包在 Windows 和 Android 上无缝通用，请遵循以下几点：

1. **只使用同步逻辑**：所有 `nova.*` 都是同步函数，不要在钩子里使用 `async`/`await` 或 `Promise`（Android Rhino 1.8.0 不支持 ES2017 `async` 函数）。
2. **语法保持 ES5/ES6 风格**：避免使用可选链 `?.`、空值合并 `??`、私有类字段 `#x` 等较新语法；循环变量优先使用 `var`（虽然 Android 宿主已内置 `const -> var` 兼容改写）。
3. **仅依赖双端通用密码学 API**：优先使用 SHA-256、HMAC、HKDF、AES-256-GCM、Base64/Base64URL、UTF-8、InflateRaw 与 RandomBytes。
4. **不要硬编码换行符与路径**：统一使用 `nova.yaml.parse` / `nova.yaml.stringify` 和 `JSON.parse` / `JSON.stringify`。
5. **异常提示对用户友好**：直接 `throw new Error("账号或密码错误")`，宿主会将错误消息直接展示在界面提示弹窗中。

---

## 八、最小可运行示例

### `plugin.json`

```json
{
  "id": "com.example.demo-vpn",
  "name": "DemoVPN",
  "version": "1.0.0",
  "apiVersion": 1,
  "author": "NovaClash",
  "description": "演示账号密码登录与定时刷新订阅的最小跨平台插件。",
  "entry": "main.js",
  "permissions": [
    "network.http",
    "secret.store",
    "profile.manage"
  ],
  "allowedHosts": [
    "api.demovpn.example"
  ],
  "hooks": [
    "onLogin",
    "onRefresh"
  ],
  "profileSource": {
    "menuTitle": "DemoVPN",
    "menuSummary": "使用账号密码导入 DemoVPN 订阅",
    "dialogTitle": "登录 DemoVPN",
    "submitLabel": "登录并导入",
    "fields": [
      {
        "key": "email",
        "label": "邮箱",
        "placeholder": "user@example.com",
        "kind": "text",
        "required": true
      },
      {
        "key": "password",
        "label": "密码",
        "placeholder": "请输入密码",
        "kind": "password",
        "required": true
      }
    ],
    "editDialog": {
      "title": "编辑 DemoVPN 配置",
      "submitLabel": "保存",
      "fields": [
        {
          "key": "name",
          "label": "配置名称",
          "placeholder": "DemoVPN",
          "kind": "text",
          "required": true
        }
      ]
    }
  }
}
```

### `main.js`

```js
var API_BASE = "https://api.demovpn.example";

function fetchSubscription(token) {
  var res = nova.http.request({
    method: "GET",
    url: API_BASE + "/v1/subscription/clash",
    headers: {
      "Authorization": "Bearer " + token,
      "User-Agent": "ClashMeta/1.18"
    },
    timeoutMs: 15000
  });
  if (res.status < 200 || res.status >= 300) {
    throw new Error("拉取订阅失败（HTTP " + res.status + "）");
  }
  return res.body;
}

function onLogin(form, ctx) {
  var email = String(form.email || "").trim();
  var password = String(form.password || "");
  if (!email || !password) {
    throw new Error("请填写完整的邮箱和密码");
  }

  var loginRes = nova.http.request({
    method: "POST",
    url: API_BASE + "/v1/auth/login",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      email: email,
      password: password,
      device_id: nova.device.id()
    })
  });
  if (loginRes.status !== 200) {
    throw new Error("登录失败（HTTP " + loginRes.status + "）");
  }

  var data = JSON.parse(loginRes.body);
  var token = data.token;
  if (!token) {
    throw new Error(data.message || "未获取到登录令牌");
  }

  nova.secret.set("account:" + email + ":token", token);
  nova.log("DemoVPN login succeeded for " + email);

  return {
    name: "DemoVPN",
    accountId: email,
    yaml: fetchSubscription(token),
    upload: data.upload || 0,
    download: data.download || 0,
    total: data.total || 0,
    expire: data.expire || 0
  };
}

function onRefresh(accountId, ctx) {
  var token = nova.secret.get("account:" + accountId + ":token");
  if (!token) {
    throw new Error("登录凭证已失效，请重新登录");
  }
  return {
    accountId: accountId,
    yaml: fetchSubscription(token)
  };
}
```

### 打包与安装

将 `plugin.json` 和 `main.js` 一起压缩为 `demo-vpn.zip`（确保两者位于压缩包根目录或同一单层文件夹下），在 NovaClash 的 **插件** 页面点击右下角 `+` 导入，随后即可在 **配置 → `+` → 插件导入** 中看到 `DemoVPN` 入口。
