import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import kotlinx.serialization.json.*
import novaclash.resources.Res
import novaclash.resources.app_icon
import org.jetbrains.compose.resources.painterResource
import top.yukonga.miuix.kmp.basic.*
import top.yukonga.miuix.kmp.icon.MiuixIcons
import top.yukonga.miuix.kmp.icon.symbol.Delete
import top.yukonga.miuix.kmp.preference.ArrowPreference as SuperArrow
import top.yukonga.miuix.kmp.preference.OverlayDropdownPreference as SuperDropdown
import top.yukonga.miuix.kmp.preference.SwitchPreference as SuperSwitch
import top.yukonga.miuix.kmp.symbol.toImageVector
import top.yukonga.miuix.kmp.theme.MiuixTheme
import top.yukonga.miuix.kmp.window.WindowDialog

fun LazyListScope.ruleList(app: ClashStore, query: String, filter: (String) -> Unit) {
    val rows = app.state.rules.map { rule ->
        listOf(rule.text("kind"), rule.text("value")).filter { it.isNotEmpty() }.joinToString(" · ") to rule.text("policy")
    }.filter { (title, policy) -> title.contains(query, true) || policy.contains(query, true) }
    item {
        SmallTitle("分流规则 · ${rows.size}")
        AdaptiveCard(Modifier.fillMaxWidth()) {
            val search = rememberTextFieldState(query)
            LaunchedEffect(search) { snapshotFlow { search.text.toString() }.collect { filter(it) } }
            AdaptiveTextField(search, label = "搜索分流规则", lineLimits = TextFieldLineLimits.SingleLine,
                modifier = Modifier.fillMaxWidth().padding(12.dp))
            if (rows.isEmpty()) BasicComponent(title = "没有匹配结果")
        }
    }
    items(rows) { (title, policy) ->
        AdaptiveCard(Modifier.fillMaxWidth().padding(top = 6.dp)) {
            BasicComponent(title = title, summary = policy)
        }
    }
}

private sealed interface Setting
private class Link(val title: String, val summary: String) : Setting
private class Info(val title: String, val summary: String) : Setting
private class Action(val key: String, val title: String, val summary: String? = null) : Setting
private class Toggle(val key: String, val title: String, val summary: String? = null, val default: Boolean = false) : Setting
private class Choice(
    val key: String, val title: String, val labels: List<String>,
    val values: List<String> = labels, val default: String = values.first()
) : Setting
private class Input(
    val key: String, val title: String, val hint: String = "留空使用默认值",
    val default: String = "", val range: IntRange? = null, val multiline: Boolean = false
) : Setting
private class Section(val title: String, vararg val rows: Setting)

private fun JsonObject.setting(key: String): String? {
    val value = if (key.startsWith("network.")) get("network").record()[key.substringAfter('.')] else get(key)
    return when (value) {
        is JsonArray -> value.joinToString("\n") { it.str() }
        is JsonObject -> value.entries.joinToString("\n") { "${it.key}=${it.value.str()}" }
        is JsonPrimitive -> value.contentOrNull
        else -> null
    }
}

private fun generalSettings(settings: JsonObject): List<Section> {
    val timeouts = (listOf(1000, 2000, 3000, 4000, 5000, 8000, 10000, 15000, 30000) +
        (settings.text("delayTimeout").toIntOrNull() ?: 5000)).distinct().sorted()
    return buildList {
        if (!isMobile()) {
            add(
                Section("启动与后台",
                    Toggle("autoLaunch", "开机自启动"),
                    Toggle("startInTray", "静默启动", "启动后隐藏主窗口"),
                    Toggle("autoRun", "自动运行", "打开 NovaClash 时启动代理", false),
                    Toggle("closeToTray", "关闭时最小化到托盘", default = true),
                    Toggle("lightweightMode", "轻量模式", "最小化到托盘时销毁界面以降低内存占用，再次打开需重新加载", false))
            )
        }
        add(Section("订阅请求",
            Input("userAgent", "用户代理", "订阅更新时使用的 User-Agent"),
            Toggle("checkCertificate", "校验 TLS 证书", "关闭校验会增加订阅和备份被篡改的风险", true)))
        add(Section("入站",
            Input("mixedPort", "混合端口", "HTTP 和 SOCKS 共用此端口，修改后会重启运行中的内核", "7890", 1..65535),
            Input("network.lanClients", "允许访问的设备", "每行填写一个私网 IPv4 地址，最多 32 个", multiline = true),
            Toggle("network.shareLan", "局域网代理", "仅允许列表中的设备连接"),
            Info("外部控制器", "本机端口 ${settings.text("controllerPort").ifBlank { "47891" }}")))
        add(Section("连接",
            Choice("delayTimeout", "延迟测试超时", timeouts.map { "$it 毫秒" }, timeouts.map { it.toString() }, "5000"),
            Toggle("closeOnSwitch", "自动关闭连接", "切换代理节点时断开已有连接"),
            Toggle("trafficUsage", "流量统计", default = true),
            Toggle("onlyStatisticsProxy", "仅统计代理流量")))
        add(Section("内核",
            Choice("network.processMode", "查找进程", listOf("跟随配置", "始终查找", "按需查找", "关闭"),
                listOf("profile", "always", "strict", "off")),
            Input("network.hosts", "Hosts", "每行填写一组域名和 IP 地址，如 example.org=192.168.1.1", multiline = true),
            Toggle("appendSystemDns", "追加系统 DNS")))
        add(Section("日志与诊断",
            Toggle("openLogs", "日志捕获", "开启后在后台记录内核与运行日志"),
            Choice("logLevel", "日志级别",
                listOf("信息", "调试", "警告", "错误", "静默"), listOf("info", "debug", "warning", "error", "silent")),
            Action("exportLogs", "导出日志", "将已捕获的运行日志导出到本地文件")))
    }
}

private val congestion = listOf("cubic", "reno", "bbr")
private fun networkSettings(settings: JsonObject) = listOf(
    Section("系统代理",
        Toggle("systemProxy", "系统代理", "将系统流量转发至本机混合端口"),
        Toggle("pac", "PAC 模式"),
        if (settings.flag("pac")) lines("pacScript", "PAC 脚本", "填写自动代理配置脚本")
        else lines("bypassDomains", "排除域名", "每行填写一个无需代理的域名")),
    Section("出站",
        Toggle("network.ipv6", "IPv6"),
        Choice("interfaceMode", "出站网卡", listOf("跟随配置", "清空", "自定义")),
        *if (settings.text("interfaceMode") == "自定义") arrayOf(Input("interfaceName", "网卡名称")) else emptyArray(),
        Choice("congestionController", "TCP 拥塞控制", congestion),
        Toggle("disableKeepAlive", "禁用 TCP 保持活动"),
        Input("keepAliveIdle", "TCP 保持活动空闲时间", "单位为秒", "600", 1..86400),
        Input("keepAliveInterval", "TCP 保持活动间隔", "单位为秒", "15", 1..86400)),
    Section("流量接管", Link("虚拟网卡 TUN", "协议栈、路由与 DNS 劫持"), Link("域名嗅探", "协议、端口与排除列表"))
)

private fun lines(key: String, title: String, hint: String = "每行填写一项") = Input(key, title, hint, multiline = true)

private val dnsSettings = listOf(
    Section("DNS 服务器",
        lines("network.servers", "默认解析服务器", "每行填写一个 IP、HTTPS 或 TLS 地址，最多 8 个"),
        Choice("network.dns", "DNS 模式", listOf("跟随配置", "Fake-IP", "Redir-Host"), listOf("profile", "fake-ip", "redir-host")),
        lines("network.policies", "分域名解析策略", "每行填写一条规则，如 +.example.org=223.5.5.5"),
        lines("dns.defaultNameserver", "引导服务器", "用于解析其他 DNS 服务器的域名，每行填写一个 IP 地址"),
        lines("dns.fallback", "备用服务器", "默认解析结果命中过滤条件时，使用备用服务器的结果"),
        Toggle("dns.fallbackLazyQuery", "按需查询备用服务器"),
        lines("dns.proxyServerNameserver", "代理节点解析服务器", "仅用于解析代理节点的域名"),
        lines("dns.proxyServerPolicy", "代理节点解析策略", "每行填写一组域名和服务器地址，以等号分隔"),
        lines("dns.directNameserver", "直连解析服务器"),
        Toggle("dns.directFollowPolicy", "直连解析遵循分域名策略")),
    Section("解析选项",
        Toggle("dns.enable", "启用 DNS", "关闭后使用系统 DNS", true),
        Input("dns.listen", "监听地址", "填写地址和端口", "127.0.0.1:1053"),
        Toggle("dns.useHosts", "使用 Hosts", default = true),
        Toggle("dns.useSystemHosts", "使用系统 Hosts", default = true),
        Toggle("network.ipv6", "解析 IPv6 地址", "与网络设置中的 IPv6 开关同步"),
        Input("dns.ipv6Timeout", "IPv6 超时", "单位为毫秒", "100", 0..60000),
        Toggle("dns.respectRules", "遵守分流规则", "需先配置代理节点解析服务器"),
        Toggle("dns.preferH3", "优先使用 HTTP/3"),
        Choice("dns.cacheAlgorithm", "缓存算法", listOf("LRU", "ARC"), listOf("lru", "arc")),
        Input("dns.cacheMaxSize", "缓存大小", "最多缓存的记录数", "4096", 1..1000000)),
    Section("Fake-IP",
        Input("dns.fakeIpRange", "IPv4 地址范围", "填写 CIDR 网段", "198.18.0.1/16"),
        Input("dns.fakeIpRange6", "IPv6 地址范围", "填写 CIDR 网段"),
        Choice("dns.filterMode", "过滤模式", listOf("黑名单", "白名单", "规则"), listOf("blacklist", "whitelist", "rule")),
        lines("dns.fakeIpFilter", "过滤列表", "黑名单中的域名返回真实地址，白名单模式下仅列表中的域名使用 Fake-IP"),
        Input("dns.fakeIpTtl", "生存时间", "单位为秒", "1", 1..86400)),
    Section("备用解析过滤",
        Toggle("dns.geoip", "按 IP 归属地过滤", default = true),
        Input("dns.geoipCode", "国家或地区代码", "填写两位地区代码", "CN"),
        lines("dns.geosite", "域名分类", "这些 GeoSite 分类直接使用备用服务器"),
        lines("dns.ipcidr", "过滤网段", "解析结果位于这些网段时改用备用服务器"),
        lines("dns.domains", "指定域名", "这些域名直接使用备用服务器"))
)

private val tunSettings = listOf(
    Section("虚拟网卡",
        Toggle("tun", "启用虚拟网卡", "需要管理员权限，切换时会重启运行中的内核"),
        Choice("network.stack", "协议栈", listOf("gVisor", "混合", "系统"), listOf("gvisor", "mixed", "system")),
        Input("network.mtu", "MTU", "取值范围为 1280 至 9000，留空使用默认值", range = 1280..9000),
        Choice("tun.congestionController", "TCP 拥塞控制", congestion),
        Input("tun.udpTimeout", "UDP 超时", "单位为秒", "300", 1..86400),
        Toggle("tun.disableIcmpForwarding", "禁用 ICMP 转发", "开启后，ping 无法反映真实延迟")),
    Section("路由",
        Toggle("network.strictRoute", "严格路由", "关闭 IPv6 时会阻断本机的 IPv6 连接"),
        Toggle("tun.bypassPrivate", "绕过私有路由地址"),
        lines("tun.routes", "路由地址", "每行填写一个 CIDR 网段"),
        lines("tun.excludeRoutes", "排除路由地址", "每行填写一个 CIDR 网段"),
        lines("tun.dnsHijack", "DNS 劫持", "留空时接管所有发往 53 端口的 DNS 请求"))
)

private val snifferSettings = listOf(
    Section("嗅探选项",
        Toggle("sniffer.enable", "启用域名嗅探"),
        Toggle("sniffer.overrideDest", "覆盖目标地址", "使用嗅探到的域名建立连接"),
        Toggle("sniffer.forceDnsMapping", "强制 DNS 映射"),
        Toggle("sniffer.parsePureIp", "解析纯 IP 连接")),
    Section("协议", *listOf("HTTP", "TLS", "QUIC").flatMap { protocol ->
        listOf(Input("sniffer.$protocol.ports", "$protocol 端口", "用逗号分隔端口或端口范围",
            if (protocol == "HTTP") "80,8080-8880" else "443"),
            Choice("sniffer.$protocol.override", "$protocol 覆盖目标地址", listOf("跟随设置", "开启", "关闭")))
    }.toTypedArray()),
    Section("匹配条件",
        lines("sniffer.forceDomain", "强制嗅探域名", "即使连接已有域名，也会嗅探列表中的域名"),
        lines("sniffer.skipDomain", "跳过域名"),
        lines("sniffer.skipSrc", "跳过来源地址"),
        lines("sniffer.skipDst", "跳过目标地址"))
)

private val ntpSettings = listOf(
    Section("时间同步",
        Toggle("ntp.enable", "启用 NTP"),
        Input("ntp.server", "服务器", "填写时间服务器的域名或 IP 地址", "time.apple.com"),
        Input("ntp.port", "端口", "NTP 服务端口", "123", 1..65535),
        Input("ntp.interval", "同步间隔", "单位为分钟", "30", 1..525600),
        Input("ntp.dialerProxy", "拨号代理", "填写代理节点或策略组名称"),
        Toggle("ntp.writeToSystem", "写入系统时间", "修改系统时间需要管理员权限"))
)

private val disclaimerMarkdown = """
# NovaClash 免责声明

> 请在使用 NovaClash 前仔细阅读以下条款。继续使用本软件即表示您已充分理解并同意本声明的全部内容。

## 一、软件性质

NovaClash 是一款基于 `Mihomo (Clash.Meta)` 内核构建的桌面端网络代理客户端，仅提供配置文件管理、规则分流与本地流量转发等工具能力，**不提供**任何代理节点、订阅链接或网络加速服务。

## 二、合规与用户责任

- 请严格遵守您所在国家及地区的相关法律法规。
- 请确认您有权使用所接入的网络、服务器与订阅服务，并仅将其用于合法合规的用途（如开发调试、学术研究、跨境办公与网络诊断）。
- 严禁将本软件用于任何违反法律法规或侵害他人合法权益的行为。

## 三、第三方配置与资源

- 订阅地址、分流规则集、图标集与处理脚本均由第三方提供。
- 导入或启用第三方配置前，请务必核实其来源与安全性，重点检查其中的路由、DNS 解析与转发策略。

## 四、隐私与本地数据

- 您的配置文件、应用设置与本地备份均仅保存在**当前设备本地**，NovaClash 不会主动收集或上传您的个人隐私数据与访问记录。
- 配置文件和备份中可能包含订阅链接或鉴权凭据，请妥善保管，避免泄露给不可信的第三方。

## 五、免责与责任限制

- 本软件按“现状”提供，不作任何明示或暗示的适用性、稳定性或持续可用性担保。
- 更改网络代理、虚拟网卡（TUN）或系统配置前，建议先备份重要数据。在适用法律允许的范围内，开发者不对因第三方服务中断、配置不当或网络环境变化造成的任何直接或间接损失承担责任。

## 六、开源协议与声明更新

本软件所集成的第三方开源组件各自遵循其对应的开源许可协议。本声明可能随版本迭代进行修订，请以当前版本附带的内容为准。
""".trimIndent()

private val aboutMarkdown = """
> 面向桌面端的现代化网络代理客户端，融合原生级动效与清晰的信息架构，让日常代理管理更顺手。

## 版本与技术栈

- **应用版本**：`v0.1.0-rc9`
- **代理内核**：`Mihomo (Clash.Meta)`
- **桌面框架**：`Tauri v2` · `Compose Multiplatform`
- **界面组件**：`Miuix 0.9.5-rc06`

## 核心特性

- **连接概览**：直观呈现出口 IP、归属地、运行状态、双色 60fps 实时流量曲线与多标签活动监控。
- **策略与节点**：支持多策略组折叠状态记忆、批量与单节点延迟测试以及快捷节点切换。
- **订阅管理**：支持订阅链接与本地 YAML 导入，清晰呈现流量配额、剩余用量与到期时间。
- **精细配置**：覆盖规则 / 全局 / 直连模式、系统代理、虚拟网卡（TUN）、DNS 与域名嗅探等完整桌面配置。

---

## 开源致谢

感谢 **Mihomo (Clash.Meta)**、**Miuix**、**Compose Multiplatform** 以及 **Tauri** 开源社区的持续贡献，让跨平台原生体验成为可能。
""".trimIndent()

@Composable
private fun parseInlineMarkdown(text: String): AnnotatedString {
    val codeBg = MiuixTheme.colorScheme.secondaryContainer
    val codeFg = MiuixTheme.colorScheme.onSecondaryContainer
    val boldColor = MiuixTheme.colorScheme.onSurfaceContainer
    return remember(text, codeBg, codeFg, boldColor) {
        buildAnnotatedString {
            var i = 0
            while (i < text.length) {
                if (text.startsWith("**", i)) {
                    val end = text.indexOf("**", i + 2)
                    if (end != -1) {
                        pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold, color = boldColor))
                        append(text.substring(i + 2, end))
                        pop()
                        i = end + 2
                        continue
                    }
                }
                if (text[i] == '`') {
                    val end = text.indexOf('`', i + 1)
                    if (end != -1) {
                        pushStyle(
                            SpanStyle(
                                fontFamily = FontFamily.Monospace,
                                background = codeBg,
                                color = codeFg
                            )
                        )
                        append(" ${text.substring(i + 1, end)} ")
                        pop()
                        i = end + 1
                        continue
                    }
                }
                append(text[i])
                i++
            }
        }
    }
}

@Composable
private fun MarkdownCard(markdown: String, modifier: Modifier = Modifier) {
    val lines = remember(markdown) { markdown.lines() }
    AdaptiveCard(
        modifier = modifier.fillMaxWidth(),
        insideMargin = PaddingValues(20.dp)
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            lines.forEach { raw ->
                val line = raw.trim()
                when {
                    line.isEmpty() -> Spacer(Modifier.height(2.dp))
                    line == "---" -> HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
                    line.startsWith("# ") -> Text(
                        text = line.removePrefix("# "),
                        style = MiuixTheme.textStyles.title3.copy(fontWeight = FontWeight.Bold),
                        color = MiuixTheme.colorScheme.onSurfaceContainer
                    )
                    line.startsWith("## ") -> Text(
                        text = line.removePrefix("## "),
                        style = MiuixTheme.textStyles.headline2.copy(fontWeight = FontWeight.SemiBold),
                        color = MiuixTheme.colorScheme.onSurfaceContainer,
                        modifier = Modifier.padding(top = 6.dp)
                    )
                    line.startsWith("### ") -> Text(
                        text = line.removePrefix("### "),
                        style = MiuixTheme.textStyles.subtitle.copy(fontWeight = FontWeight.SemiBold),
                        color = MiuixTheme.colorScheme.onSurfaceContainer,
                        modifier = Modifier.padding(top = 4.dp)
                    )
                    line.startsWith("> ") -> {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(10.dp))
                                .background(MiuixTheme.colorScheme.surface)
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .width(3.dp)
                                    .height(18.dp)
                                    .clip(RoundedCornerShape(2.dp))
                                    .background(MiuixTheme.colorScheme.primary)
                            )
                            Text(
                                text = parseInlineMarkdown(line.removePrefix("> ")),
                                style = MiuixTheme.textStyles.body2,
                                color = MiuixTheme.colorScheme.onSurfaceSecondary,
                                modifier = Modifier.weight(1f)
                            )
                        }
                    }
                    line.startsWith("- ") || line.startsWith("* ") -> {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(start = 4.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Text(
                                text = "•",
                                style = MiuixTheme.textStyles.body2.copy(fontWeight = FontWeight.Bold),
                                color = MiuixTheme.colorScheme.primary
                            )
                            Text(
                                text = parseInlineMarkdown(line.drop(2)),
                                style = MiuixTheme.textStyles.body2,
                                color = MiuixTheme.colorScheme.onSurfaceSecondary,
                                modifier = Modifier.weight(1f)
                            )
                        }
                    }
                    else -> Text(
                        text = parseInlineMarkdown(line),
                        style = MiuixTheme.textStyles.body2,
                        color = MiuixTheme.colorScheme.onSurfaceSecondary
                    )
                }
            }
        }
    }
}

private fun sections(page: String?, settings: JsonObject): List<Section> = when (page) {
    null -> buildList {
        if (isMobile()) {
            add(
                Section(
                    "功能",
                    Link("规则", "查看当前生效的分流规则"),
                    Link("插件", "管理已安装的扩展插件")
                )
            )
        }
        add(
            Section(
                "设置",
                Choice(
                    "language", "语言",
                    listOf("跟随系统", "简体中文", "英语", "西班牙语", "法语", "日语", "韩语", "俄语")
                ),
                Link("外观与主题", "主题模式、主题色与动效"),
                Link("备份与恢复", "本地备份与 WebDAV 设置"),
                Link("通用", if (isMobile()) "订阅请求、入站、连接与日志" else "启动与后台、入站、连接与日志"),
                Link("高级配置", "网络、DNS、虚拟网卡、域名嗅探与时间同步")
            )
        )
        add(Section("其他", Link("免责声明", "使用说明、隐私与责任"), Link("关于", "NovaClash v0.1.0-rc9")))
    }
    "外观与主题" -> listOf(
        Section("显示",
            Choice("themeColor", "主题色", listOf("默认", "蓝色", "绿色", "紫色", "橙色"))),
        Section("动效与材质",
            Choice("tabAnimation", "页面动画", listOf("淡入", "滑动", "无"), default = "淡入"),
            Choice("liquidGlass", "液态玻璃", if (isMobile()) listOf("无", "标准", "极致") else listOf("无", "标准"))))
    "备份与恢复" -> listOf(
        Section("远程账户",
            Input("webdavUrl", "WebDAV 地址", "请填写不含登录信息的 HTTPS 地址"),
            Input("webdavUser", "用户名", "填写 WebDAV 账户名"),
            Input("webdavPath", "远程目录", "填写备份文件所在目录", "/NovaClash/")),
        Section("恢复选项", Choice("restoreStrategy", "本地恢复范围", listOf("全部设置", "仅外观"))))
    "通用" -> generalSettings(settings)
    "高级配置" -> listOf(
        Section("网络与解析", Link("网络", "系统代理、排除域名与出站网卡"), Link("DNS", "解析服务器、缓存与 Fake-IP"),
            Link("虚拟网卡 TUN", "协议栈、路由与 DNS 劫持")),
        Section("内核", Link("域名嗅探", "HTTP、TLS 与 QUIC"), Link("NTP", "时间服务器与同步间隔")),
        Section("自定义资源", Link("附加规则", "分流规则与匹配顺序"), Link("脚本", "配置处理脚本"),
            Link("资源管理", "代理、规则集、筛选与图标集")))
    "附加规则" -> listOf(Section("规则列表",
        Choice("rules.position", "匹配顺序", listOf("配置规则之前", "配置规则之后")),
        lines("rules.extra", "附加规则", "每行填写一条分流规则，如 DOMAIN-SUFFIX,example.org,DIRECT")))
    "脚本" -> listOf(Section("脚本管理", lines("scripts", "配置处理脚本", "每行填写一个脚本文件路径")))
    "资源管理" -> listOf(
        Section("代理与规则", lines("custom.proxies", "自定义代理", "每行填写一个代理名称"),
            lines("custom.providers", "规则集", "每行填写一个规则集地址"),
            lines("custom.filters", "筛选", "每行填写一个节点名称筛选条件")),
        Section("图标", lines("custom.iconSets", "图标集", "每行填写一个图标集地址")))
    "网络" -> networkSettings(settings)
    "DNS" -> dnsSettings
    "虚拟网卡 TUN" -> tunSettings
    "域名嗅探" -> snifferSettings
    "NTP" -> ntpSettings
    else -> emptyList()
}

@Composable
fun SettingsPage(app: ClashStore, subpage: String?, onNavigate: (String) -> Unit) {
    val settings = app.state.settings
    val enabled = true
    var editing by remember(subpage) { mutableStateOf<Input?>(null) }
    if (subpage == "免责声明") {
        MarkdownCard(disclaimerMarkdown)
        return
    }
    if (subpage == "关于") {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(top = 12.dp, bottom = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Image(
                    painter = painterResource(Res.drawable.app_icon),
                    contentDescription = "NovaClash",
                    modifier = Modifier.size(72.dp).clip(RoundedCornerShape(18.dp))
                )
                Text(
                    text = "NovaClash",
                    style = MiuixTheme.textStyles.title2.copy(fontWeight = FontWeight.Bold),
                    color = MiuixTheme.colorScheme.onSurface
                )
            }
            val info = app.updateInfo
            val hasUpdate = info?.flag("hasUpdate") == true
            val updateSummary = when {
                app.checkingUpdate -> "正在检查 GitHub 最新版本…"
                hasUpdate -> "发现新版本 v${info?.text("latestVersion").orEmpty()}，点击查看与下载"
                info != null -> "当前已是最新版本 (v${info.text("currentVersion").ifBlank { "0.1.0-rc9" }})"
                else -> "当前版本 v0.1.0-rc9，点击检查更新"
            }
            AdaptiveCard(Modifier.fillMaxWidth()) {
                SuperArrow(
                    title = "检查更新",
                    summary = updateSummary,
                    enabled = !app.checkingUpdate,
                    onClick = {
                        if (hasUpdate) {
                            app.updateDialogOpen = true
                        } else {
                            app.checkUpdate(silent = false)
                        }
                    }
                )
                AdaptiveDropdown(
                    items = app.updateMirrors,
                    title = "更新下载加速",
                    summary = "下载缓慢时可切换加速代理节点",
                    selectedIndex = app.updateMirrors.indexOf(app.updateMirror).coerceAtLeast(0),
                    onSelectedIndexChange = { idx ->
                        app.chooseUpdateMirror(app.updateMirrors[idx])
                    }
                )
            }
            MarkdownCard(aboutMarkdown)
            AdaptiveCard(Modifier.fillMaxWidth()) {
                SuperArrow(
                    title = "免责声明",
                    summary = "查看使用说明、隐私与责任条款",
                    onClick = { onNavigate("免责声明") }
                )
            }
        }
        return
    }
    if (subpage == "外观与主题") {
        SmallTitle("主题模式")
        AdaptiveCard(Modifier.fillMaxWidth()) {
            AdaptiveTabRow(themes, app.theme, app::chooseTheme, Modifier.fillMaxWidth().padding(12.dp))
        }
    }
    if (subpage == "备份与恢复") LocalBackup(app, enabled)
    if (subpage == "资源管理") ProvidersSection(app, enabled)
    if (subpage == "虚拟网卡 TUN") {
        val serviceStatusText = when {
            app.serviceRunning -> "已运行"
            app.serviceInstalled -> "已安装未运行"
            else -> "未安装"
        }
        SmallTitle("系统服务")
        AdaptiveCard(Modifier.fillMaxWidth()) {
            BasicComponent(
                title = "服务状态",
                summary = serviceStatusText
            )
            if (!app.serviceRunning) {
                SuperArrow(
                    title = "安装系统服务",
                    summary = "安装后开启虚拟网卡无需再次弹出管理员确认",
                    enabled = !app.busy,
                    onClick = { app.installService() }
                )
            }
            if (app.serviceInstalled) {
                SuperArrow(
                    title = "卸载系统服务",
                    summary = "停止并移除 NovaClash 系统服务",
                    enabled = !app.busy,
                    onClick = { app.uninstallService() }
                )
            }
        }
    }
    for (section in sections(subpage, settings)) {
        SmallTitle(section.title)
        AdaptiveCard(Modifier.fillMaxWidth()) {
            section.rows.forEach { row ->
                when (row) {
                    is Link -> {
                        val linkSummary = if (subpage == null && row.title == "关于" && app.updateInfo?.flag("hasUpdate") == true) {
                            "发现新版本 v${app.updateInfo?.text("latestVersion").orEmpty()}"
                        } else {
                            row.summary
                        }
                        SuperArrow(title = row.title, summary = linkSummary, onClick = { onNavigate(row.title) })
                    }
                    is Info -> BasicComponent(title = row.title, summary = row.summary)
                    is Action -> SuperArrow(
                        title = row.title,
                        summary = row.summary,
                        enabled = true,
                        onClick = {
                            if (row.key == "exportLogs") app.exportLogs()
                        }
                    )
                    is Toggle -> SuperSwitch(
                        checked = settings.setting(row.key)?.toBooleanStrictOrNull() ?: row.default,
                        onCheckedChange = { app.patch(row.key, JsonPrimitive(it)) },
                        title = row.title, summary = row.summary, enabled = enabled)
                    is Choice -> {
                        val current = settings.setting(row.key) ?: row.default
                        AdaptiveDropdown(items = row.labels, title = row.title, enabled = enabled,
                            selectedIndex = row.values.indexOf(current).coerceAtLeast(0),
                            onSelectedIndexChange = { index ->
                                val value = row.values[index]
                                app.patch(row.key, if (row.key == "delayTimeout") JsonPrimitive(value.toInt()) else JsonPrimitive(value))
                            })
                    }
                    is Input -> {
                        val value = settings.setting(row.key) ?: row.default
                        val summary = when {
                            value.isEmpty() -> row.hint
                            row.multiline -> "已设置 ${value.lines().size} 项"
                            else -> value
                        }
                        SuperArrow(title = row.title, summary = summary, enabled = enabled, onClick = { editing = row })
                    }
                }
            }
        }
    }
    if (subpage == "外观与主题") {
        SmallTitle("背景图")
        AdaptiveCard(Modifier.fillMaxWidth()) {
            SuperArrow(
                title = if (app.bgImageBase64.isBlank()) "上传背景图" else "更换背景图",
                summary = app.bgImageName.ifBlank { "支持 PNG、JPG、WebP 格式" },
                onClick = { app.pickBackgroundImage() }
            )
            if (app.bgImageBase64.isNotBlank()) {
                SuperArrow(
                    title = "移除背景图",
                    summary = "恢复默认纯色背景",
                    onClick = { app.clearBackgroundImage() }
                )
                SliderSettingRow(
                    title = "背景不透明度",
                    valueText = "${(app.bgOpacity * 100f).roundToInt()}%",
                    value = app.bgOpacity,
                    valueRange = 0f..1f,
                    onValueChange = { app.updateBgOpacity(it) }
                )
                SliderSettingRow(
                    title = "背景模糊度",
                    valueText = "${(app.bgBlur / 32f * 100f).roundToInt()}%",
                    value = app.bgBlur,
                    valueRange = 0f..32f,
                    onValueChange = { app.updateBgBlur(it) }
                )
                SliderSettingRow(
                    title = "卡片不透明度",
                    valueText = "${(app.cardOpacity * 100f).roundToInt()}%",
                    value = app.cardOpacity,
                    valueRange = 0f..1f,
                    onValueChange = { app.updateCardOpacity(it) }
                )
                SliderSettingRow(
                    title = "卡片模糊度",
                    valueText = "${(((app.cardBlur - 1f) / 31f).coerceIn(0f, 1f) * 100f).roundToInt()}%",
                    value = app.cardBlur.coerceIn(1f, 32f),
                    valueRange = 1f..32f,
                    onValueChange = { app.updateCardBlur(it) }
                )
            }
        }
    }
    editing?.let { input -> EditSetting(app, input, enabled) { editing = null } }
}

@Composable
private fun SliderSettingRow(
    title: String,
    valueText: String,
    value: Float,
    valueRange: ClosedFloatingPointRange<Float>,
    onValueChange: (Float) -> Unit,
) {
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Text(
                text = title,
                style = MiuixTheme.textStyles.headline2,
                color = MiuixTheme.colorScheme.onSurfaceContainer
            )
            Text(
                text = valueText,
                style = MiuixTheme.textStyles.body2.copy(fontFeatureSettings = "tnum"),
                color = MiuixTheme.colorScheme.onSurfaceVariantSummary
            )
        }
        Slider(
            value = value,
            onValueChange = onValueChange,
            valueRange = valueRange,
            modifier = Modifier.fillMaxWidth()
        )
    }
}

@Composable
private fun EditSetting(app: ClashStore, input: Input, enabled: Boolean, dismiss: () -> Unit) {
    val settings = app.state.settings
    val field = rememberTextFieldState(settings.setting(input.key) ?: input.default)
    var error by remember { mutableStateOf<String?>(null) }
    WindowDialog(show = true, title = input.title, summary = error ?: input.hint, onDismissRequest = dismiss) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            TextField(state = field, label = input.title, modifier = Modifier.fillMaxWidth(),
                lineLimits = if (input.multiline) TextFieldLineLimits.MultiLine(3, 7) else TextFieldLineLimits.SingleLine)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                TextButton("取消", dismiss, Modifier.weight(1f))
                TextButton("保存", {
                    val value = field.text.toString().trim()
                    val number = value.toIntOrNull()
                    val range = input.range
                    error = when {
                        range != null && !(value.isBlank() && input.key == "network.mtu") &&
                            (number == null || number !in range) -> "请输入 ${range.first} 至 ${range.last} 之间的整数"
                        input.key == "mixedPort" && number == (settings.text("controllerPort").toIntOrNull() ?: 47891) -> "混合端口与控制端口冲突"
                        input.key == "webdavUrl" && value.isNotEmpty() &&
                            !Regex("https://[^/@\\s?#]+(?:/[^\\s?#]*)?").matches(value) -> "请填写有效的 WebDAV 地址"
                        else -> null
                    }
                    if (error == null) {
                        app.patch(input.key, if (range != null && number != null) JsonPrimitive(number) else JsonPrimitive(value))
                        dismiss()
                    }
                }, Modifier.weight(1f), enabled = enabled)
            }
        }
    }
}

@Composable
private fun PluginsKindLabel(kind: String): String = when (kind) {
    "yaml-merge" -> "YAML 配置合并"
    "js-plugin" -> "扩展插件"
    "js-script" -> "脚本插件"
    "rule-pack" -> "规则数据包"
    else -> "扩展插件包"
}

private fun formatPluginSize(bytes: Long): String = when {
    bytes >= 1024 * 1024 -> "${((bytes / (1024.0 * 1024.0)) * 10.0).roundToInt() / 10.0} MB"
    bytes >= 1024 -> "${(bytes / 1024.0).roundToInt()} KB"
    else -> "$bytes B"
}

@Composable
fun PluginsPage(app: ClashStore) {
    val plugins = app.state.plugins
    val sym = MiuixIcons.Symbol
    var deleting by remember { mutableStateOf<JsonObject?>(null) }
    var menuId by remember { mutableStateOf<String?>(null) }
    var menuPos by remember { mutableStateOf(Offset.Zero) }

    SmallTitle("已安装插件 · ${plugins.size}")
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        plugins.forEach { plugin ->
            val id = plugin.text("id")
            val name = plugin.text("name")
            val kind = plugin.text("kind")
            val size = plugin["size"]?.jsonPrimitive?.longOrNull ?: 0L
            val enabled = plugin.flag("enabled")
            val version = plugin.text("version")
            val author = plugin.text("author")
            val perms = plugin["permissions"].array().map { it.str() }.filter { it.isNotBlank() }
            val hooks = plugin["hooks"].array().map { it.str() }
            val affectsConfig = kind == "yaml-merge" || "onConfigBuild" in hooks
            val metaParts = buildList {
                add(PluginsKindLabel(kind))
                if (version.isNotBlank()) add("v$version")
                if (author.isNotBlank()) add(author)
                add(formatPluginSize(size))
            }
            val summary = metaParts.joinToString(" · ")
            val desc = plugin.text("description")
            val permLine = if (perms.isNotEmpty()) "权限：${perms.joinToString("、")}" else ""
            Box(Modifier.fillMaxWidth()) {
                AdaptiveCard(
                    modifier = Modifier
                        .fillMaxWidth()
                        .pointerInput(id) {
                            awaitPointerEventScope {
                                while (true) {
                                    val event = awaitPointerEvent()
                                    if (event.type == PointerEventType.Press && event.buttons.isSecondaryPressed) {
                                        menuPos = event.changes.firstOrNull()?.position ?: Offset.Zero
                                        menuId = id
                                    }
                                }
                            }
                        },
                    insideMargin = PaddingValues(16.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
                            Text(
                                text = name,
                                style = MiuixTheme.textStyles.headline2,
                                color = MiuixTheme.colorScheme.onSurfaceContainer
                            )
                            Spacer(Modifier.height(4.dp))
                            Text(
                                text = summary,
                                style = MiuixTheme.textStyles.footnote1,
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                            )
                            if (desc.isNotBlank()) {
                                Spacer(Modifier.height(2.dp))
                                Text(
                                    text = desc,
                                    style = MiuixTheme.textStyles.footnote2,
                                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                                )
                            }
                            if (permLine.isNotBlank()) {
                                Spacer(Modifier.height(2.dp))
                                Text(
                                    text = permLine,
                                    style = MiuixTheme.textStyles.footnote2,
                                    color = MiuixTheme.colorScheme.onSurfaceVariantActions
                                )
                            }
                        }
                        Switch(
                            checked = enabled,
                            onCheckedChange = { app.togglePlugin(id, it, affectsConfig) },
                            enabled = !app.busy
                        )
                    }
                }
                var ctxBounds by remember { mutableStateOf(Rect.Zero) }
                Box(
                    modifier = Modifier
                        .offset { IntOffset(menuPos.x.roundToInt(), menuPos.y.roundToInt()) }
                        .size(1.dp)
                        .onGloballyPositioned { ctxBounds = it.boundsInWindow() }
                ) {
                    AdaptiveCascadingListPopup(
                        show = menuId == id,
                        alignment = PopupPositionProvider.Align.Start,
                        anchorBounds = ctxBounds,
                        onDismissRequest = { menuId = null },
                        entries = listOf(
                            DropdownEntry(
                                items = listOf(
                                    DropdownItem(
                                        text = "删除",
                                        enabled = !app.busy,
                                        icon = { m -> Icon(sym.Delete.toImageVector(), null, m.size(18.dp)) },
                                        onClick = {
                                            menuId = null
                                            deleting = plugin
                                        }
                                    )
                                )
                            )
                        )
                    )
                }
            }
        }
    }

    WindowDialog(
        show = deleting != null,
        title = "删除插件？",
        summary = deleting?.text("name"),
        onDismissRequest = { deleting = null }
    ) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            TextButton("取消", { deleting = null }, Modifier.weight(1f))
            TextButton("删除", {
                deleting?.let {
                    val hooks = it["hooks"].array().map { h -> h.str() }
                    app.removePlugin(it.text("id"), it.text("kind") == "yaml-merge" || "onConfigBuild" in hooks)
                }
                deleting = null
            }, Modifier.weight(1f))
        }
    }
}

@Composable
private fun ProvidersSection(app: ClashStore, enabled: Boolean) {
    val proxyProviders = app.state.proxyProviders
    val ruleProviders = app.state.ruleProviders
    if (proxyProviders.isNotEmpty()) {
        SmallTitle("代理集合 · ${proxyProviders.size}")
        AdaptiveCard(Modifier.fillMaxWidth()) {
            proxyProviders.forEach { p ->
                val name = p.text("name")
                val count = p.text("count").ifBlank { "0" }
                val source = p.text("source")
                val remote = p.flag("remote")
                BasicComponent(
                    title = name,
                    summary = "$source · $count 个节点",
                    endActions = {
                        if (remote) {
                            TextButton("更新", { app.refreshProvider("proxy", name) }, enabled = enabled)
                        }
                    }
                )
            }
        }
    }
    if (ruleProviders.isNotEmpty()) {
        SmallTitle("规则集合 · ${ruleProviders.size}")
        AdaptiveCard(Modifier.fillMaxWidth()) {
            ruleProviders.forEach { p ->
                val name = p.text("name")
                val count = p.text("count").ifBlank { "0" }
                val source = p.text("source")
                val remote = p.flag("remote")
                BasicComponent(
                    title = name,
                    summary = "$source · $count 条规则",
                    endActions = {
                        if (remote) {
                            TextButton("更新", { app.refreshProvider("rule", name) }, enabled = enabled)
                        }
                    }
                )
            }
        }
    }
}

@Composable
private fun LocalBackup(app: ClashStore, enabled: Boolean) {
    var restore by remember { mutableStateOf(false) }
    var encryptAction by remember { mutableStateOf<String?>(null) }
    val appearanceOnly = app.state.settings.text("restoreStrategy") == "仅外观"
    SmallTitle("本地设置")
    AdaptiveCard(Modifier.fillMaxWidth()) {
        SuperArrow(title = "创建备份", summary = "在本机保留一份设置备份，不包含订阅和配置文件",
            enabled = enabled, onClick = { app.backupSettings() })
        SuperArrow(title = "恢复设置", summary = "从本机最近一次备份恢复",
            enabled = enabled, onClick = { restore = true })
        SuperArrow(title = "导出加密备份 (.nova)", summary = "使用密码加密导出所有配置与设置",
            enabled = enabled, onClick = { encryptAction = "export" })
        SuperArrow(title = "导入加密备份 (.nova)", summary = "选择本地加密备份文件并合并恢复",
            enabled = enabled, onClick = { encryptAction = "import" })
    }
    SmallTitle("WebDAV 同步")
    AdaptiveCard(Modifier.fillMaxWidth()) {
        SuperArrow(title = "上传至 WebDAV", summary = "加密后上传至上方配置的 WebDAV 地址",
            enabled = enabled, onClick = { encryptAction = "dav-upload" })
        SuperArrow(title = "从 WebDAV 恢复", summary = "下载并解密合并远端备份文件",
            enabled = enabled, onClick = { encryptAction = "dav-download" })
    }
    WindowDialog(show = restore, title = "恢复设置？",
        summary = if (appearanceOnly) "将覆盖当前外观设置。" else "将覆盖当前应用和网络设置，可能会重启内核并更改系统代理及开机启动状态。",
        onDismissRequest = { restore = false }) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            TextButton("取消", { restore = false }, Modifier.weight(1f))
            TextButton("恢复", {
                restore = false
                app.restoreSettings(appearanceOnly)
            }, Modifier.weight(1f), enabled = enabled)
        }
    }
    encryptAction?.let { action ->
        val isDav = action.startsWith("dav-")
        val pwdState = rememberTextFieldState()
        val davPwdState = rememberTextFieldState()
        val title = when (action) {
            "export" -> "导出加密备份"
            "import" -> "导入加密备份"
            "dav-upload" -> "上传至 WebDAV"
            else -> "从 WebDAV 恢复"
        }
        WindowDialog(
            show = true,
            title = title,
            summary = "备份密码至少需要 12 个字符",
            onDismissRequest = { encryptAction = null }
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                TextField(
                    state = pwdState,
                    label = "备份密码",
                    lineLimits = TextFieldLineLimits.SingleLine,
                    modifier = Modifier.fillMaxWidth()
                )
                if (isDav) {
                    TextField(
                        state = davPwdState,
                        label = "WebDAV 密码",
                        lineLimits = TextFieldLineLimits.SingleLine,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    TextButton("取消", { encryptAction = null }, Modifier.weight(1f))
                    TextButton("确定", {
                        val pwd = pwdState.text.toString()
                        val davPwd = davPwdState.text.toString()
                        encryptAction = null
                        when (action) {
                            "export" -> app.exportEncryptedBackup(pwd)
                            "import" -> app.importEncryptedBackup(pwd)
                            "dav-upload" -> app.uploadWebDav(pwd, davPwd)
                            "dav-download" -> app.restoreWebDav(pwd, davPwd)
                        }
                    }, Modifier.weight(1f), enabled = enabled && pwdState.text.length >= 12)
                }
            }
        }
    }
}
