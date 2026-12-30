import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.serialization.json.*

private const val storageKey = "nova.state.v9"

private const val backupKey = "nova.settings.backup.v1"
private const val preferencesKey = "nova.preferences.v1"

private fun isKernelRestartKey(key: String): Boolean =
    key in setOf(
        "tun", "mixedPort", "network", "interfaceMode", "interfaceName",
        "congestionController", "disableKeepAlive", "keepAliveIdle",
        "keepAliveInterval", "appendSystemDns"
    ) || key.startsWith("network.") || key.startsWith("sniffer.") ||
        key.startsWith("ntp.") || key.startsWith("dns.") ||
        key.startsWith("tun.") || key.startsWith("rules.")

private fun localPreferences() = runCatching {
    Json.parseToJsonElement(readLocal(preferencesKey)).jsonObject
}.getOrDefault(emptyObject)

private fun defaultState(): JsonObject {
    val allProxies = listOf(
        "香港BGP1[x1|Vless]@10Gbps", "香港BGP2[x1|Vless]@10Gbps", "香港BGP3[x1|Vless]@10Gbps", "香港BGP4[x1|Vless]@10Gbps", "香港BGP5[x1|Vless]@10Gbps",
        "日本BGP1[x1|Vless]@10Gbps", "日本BGP2[x1|Vless]@10Gbps", "日本BGP3[x1|Vless]@10Gbps", "日本BGP4[x1|Vless]@10Gbps", "日本BGP5[x1|Vless]@10Gbps",
        "台湾HiNet1[x1|Vless]@1Gbps", "台湾HiNet2[x1|Vless]@1Gbps", "台湾HiNet3[x1|Vless]@1Gbps", "台湾HiNet4[x1|Vless]@1Gbps", "台湾HiNet5[x1|Vless]@1Gbps",
        "新加坡BGP1[x1|Vless]@10Gbps", "新加坡BGP2[x1|Vless]@10Gbps", "新加坡BGP3[x1|Vless]@10Gbps", "新加坡BGP4[x1|Vless]@10Gbps", "新加坡BGP5[x1|Vless]@10Gbps",
        "美国BGP1[x1|Vless]@10Gbps", "美国BGP2[x1|Vless]@10Gbps", "美国BGP3[x1|Vless]@10Gbps", "美国BGP4[x1|Vless]@10Gbps", "美国BGP5[x1|Vless]@10Gbps",
        "美国OVH1[x1|Vless]@1Gbps"
    )
    fun groupObj(now: String, members: List<String>) = buildJsonObject {
        put("type", "Selector"); put("now", now)
        putJsonArray("all") { members.forEach { add(it) } }
    }
    val mainGroup = "NovaClash"
    val withMain = listOf(mainGroup) + allProxies
    val withDirectMain = listOf("DIRECT", mainGroup) + allProxies
    val nodes = buildJsonObject {
        put(mainGroup, groupObj(allProxies.first(), allProxies))
        put("AIs", groupObj(mainGroup, withMain))
        put("Netflix", groupObj(mainGroup, withMain))
        put("Disney", groupObj(mainGroup, withMain))
        put("HBO", groupObj(mainGroup, withMain))
        put("Bahamut", groupObj(mainGroup, withMain))
        put("Bilibili", groupObj("DIRECT", withDirectMain))
        put("Apple", groupObj("DIRECT", withDirectMain))
        put("Steam", groupObj("DIRECT", listOf("DIRECT", mainGroup)))
        put("Telegram", groupObj(mainGroup, withMain))
        put("Others", groupObj(mainGroup, listOf(mainGroup, "DIRECT")))
        put("Direct", groupObj("DIRECT", listOf("DIRECT", mainGroup)))
        allProxies.forEach { name ->
            put(name, buildJsonObject { put("type", "vless") })
        }
    }
    val entries = buildJsonArray {
        listOf(
            Triple("DOMAIN-SUFFIX", "github.com", mainGroup),
            Triple("DOMAIN-SUFFIX", "openai.com", "AIs"),
            Triple("DOMAIN-SUFFIX", "netflix.com", "Netflix"),
            Triple("DOMAIN-SUFFIX", "bilibili.com", "Bilibili"),
            Triple("GEOIP", "CN", "Direct"),
            Triple("MATCH", "", "Others"),
        ).forEach { (k, v, p) ->
            addJsonObject { put("kind", k); put("value", v); put("policy", p) }
        }
    }
    val primary = buildJsonObject {
        put("id", "sub-primary")
        put("name", "默认配置")
        put("url", "http://127.0.0.1:1420/sample.yaml")
        put("proxies", allProxies.size); put("groups", 12); put("rules", 6)
        put("upload", 34500000000L)
        put("download", 103400000000L)
        put("total", 536870912000L)
        put("expire", 1813075200L)
        put("updatedAt", (nowEpochSeconds() - 180).toLong())
        put("nodes", nodes); put("entries", entries)
    }
    return buildJsonObject {
        put("active", "sub-primary")
        putJsonArray("items") { add(primary) }
        putJsonArray("connections") {}
        putJsonObject("settings") {
            put("mode", "rule"); put("systemProxy", true); put("systemProxyOwned", true)
            put("tun", false); put("mixedPort", 7890); put("delayTimeout", 5000); put("closeOnSwitch", true)
        }
        put("running", true)
    }
}

class ClashStore(private val scope: CoroutineScope) {
    val desktop = isDesktop()
    val windowLabel = currentWindowLabel().ifBlank { "main" }
    val native = desktop && windowLabel == "main"
    var state by mutableStateOf(ClashSnapshot())
        private set
    var busy by mutableStateOf(false)
    var updatingProfileId by mutableStateOf<String?>(null)
        private set
    var importingLabel by mutableStateOf<String?>(null)
        private set
    var message by mutableStateOf("")
    var needsElevation by mutableStateOf(false)
    var serviceInstalled by mutableStateOf(false)
        private set
    var serviceRunning by mutableStateOf(false)
        private set
    var needsService by mutableStateOf(false)
    var ipSnapshot by mutableStateOf(IpSnapshot("UN", "正在检测...", "", "", "检测中"))
        private set
    var ipLoading by mutableStateOf(false)
        private set
    var coreCheckedOnce by mutableStateOf(false)
        private set
    val updateMirrors = listOf("直连 GitHub", "gh-proxy.com", "ghfast.top")
    var updateMirror by mutableStateOf(
        readLocal("nova.updateMirror.v1").takeIf { it in listOf("直连 GitHub", "gh-proxy.com", "ghfast.top") }
            ?: "直连 GitHub"
    )
    var updateInfo by mutableStateOf<JsonObject?>(null)
        private set
    var checkingUpdate by mutableStateOf(false)
        private set
    var updateDialogOpen by mutableStateOf(false)
    var updateDownloadStatus by mutableStateOf("idle")
        private set
    var updateDownloadedBytes by mutableStateOf(0L)
        private set
    var updateTotalBytes by mutableStateOf(0L)
        private set
    var updateSpeedBps by mutableStateOf(0L)
        private set
    var updateFilePath by mutableStateOf("")
        private set
    var updateError by mutableStateOf("")
        private set
    private var updateCheckAttempted = false
    private var updatePollJob: Job? = null
    private var ipGeneration = 0L
    private var lastIpKey: String = ""
    private var ipJob: Job? = null
    var theme by mutableStateOf(readLocal("nova.theme").toIntOrNull()?.takeIf { it in themes.indices } ?: 0)
    var bgImageBase64 by mutableStateOf(readLocal("nova.bgImage.v1"))
    var bgImageName by mutableStateOf(readLocal("nova.bgImageName.v1"))
    var bgOpacity by mutableFloatStateOf(readLocal("nova.bgOpacity.v1").toFloatOrNull()?.coerceIn(0f, 1f) ?: 0.35f)
    var bgBlur by mutableFloatStateOf(readLocal("nova.bgBlur.v1").toFloatOrNull()?.coerceIn(0f, 32f) ?: 0f)
    var cardOpacity by mutableFloatStateOf(readLocal("nova.cardOpacity.v1").toFloatOrNull()?.coerceIn(0f, 1f) ?: 0.85f)
    var cardBlur by mutableFloatStateOf(readLocal("nova.cardBlur.v1").toFloatOrNull()?.coerceIn(1f, 32f) ?: 12f)
    val delays = mutableStateMapOf<String, String>()
    val expandedGroups = mutableStateMapOf<String, Boolean>().apply {
        val saved = readLocal("nova.expandedGroups.v1")
        if (saved.isNotBlank()) {
            runCatching {
                Json.parseToJsonElement(saved).jsonArray.forEach { put(it.str(), true) }
            }
        }
    }
    private var autoStartAttempted = false

    fun pickBackgroundImage() {
        scope.launch {
            runCatching {
                val picked = pickImage() ?: return@runCatching
                val b64 = picked.text("base64")
                val name = picked.text("name")
                if (b64.isNotBlank()) {
                    if (!writeLocal("nova.bgImage.v1", b64)) {
                        message = "图片体积过大，保存失败"
                        return@runCatching
                    }
                    writeLocal("nova.bgImageName.v1", name)
                    bgImageBase64 = b64
                    bgImageName = name
                }
            }.onFailure { message = it.message ?: "无法读取图片" }
        }
    }

    fun clearBackgroundImage() {
        writeLocal("nova.bgImage.v1", "")
        writeLocal("nova.bgImageName.v1", "")
        bgImageBase64 = ""
        bgImageName = ""
    }

    fun updateBgOpacity(value: Float) {
        val clamped = value.coerceIn(0f, 1f)
        bgOpacity = clamped
        writeLocal("nova.bgOpacity.v1", clamped.toString())
    }

    fun updateBgBlur(value: Float) {
        val clamped = value.coerceIn(0f, 32f)
        bgBlur = clamped
        writeLocal("nova.bgBlur.v1", clamped.toString())
    }

    fun updateCardOpacity(value: Float) {
        val clamped = value.coerceIn(0f, 1f)
        cardOpacity = clamped
        writeLocal("nova.cardOpacity.v1", clamped.toString())
    }

    fun updateCardBlur(value: Float) {
        val clamped = value.coerceIn(1f, 32f)
        cardBlur = clamped
        writeLocal("nova.cardBlur.v1", clamped.toString())
    }

    private fun applyServiceStatus(status: JsonObject) {
        serviceInstalled = status.flag("installed")
        serviceRunning = status.flag("running")
    }

    fun installService() = runTask {
        val retryTun = needsService
        needsService = false
        if (!native) {
            message = "当前环境不支持系统服务"
            return@runTask
        }
        val res = invoke("install_service").record()
        applyServiceStatus(res)
        if (serviceRunning) {
            if (retryTun) {
                applyCommand("update_settings", obj("patch" to obj("tun" to JsonPrimitive(true))))
                message = "系统服务已安装并启动，虚拟网卡已开启"
            } else {
                message = "系统服务已安装并启动"
            }
        } else {
            message = "系统服务已安装，但尚未运行"
        }
    }

    fun uninstallService() = runTask {
        if (!native) {
            message = "当前环境不支持系统服务"
            return@runTask
        }
        val res = invoke("uninstall_service").record()
        applyServiceStatus(res)
        reload()
        message = "系统服务已卸载"
    }

    fun relaunchAsAdmin() = runTask {
        needsElevation = false
        needsService = false
        if (native) {
            invoke("relaunch_as_admin")
        }
    }

    fun importPluginFile() = runTask {
        val picked = pickPluginFile() ?: return@runTask
        val name = picked.text("name")
        val base64 = picked.text("base64")
        if (name.isBlank()) return@runTask
        if (native) {
            val imported = invoke(
                "import_plugin",
                obj("name" to JsonPrimitive(name), "contentBase64" to JsonPrimitive(base64))
            ).record()
            val kind = imported.text("kind")
            val hooks = imported["hooks"].array().map { it.str() }
            if (kind == "yaml-merge" || "onConfigBuild" in hooks) {
                invoke("reload_core")
            }
            reload()
            val displayName = imported.text("name").ifBlank { name }
            message = "已导入插件：$displayName"
        } else {
            message = "已选择插件文件：$name"
        }
    }

    fun togglePlugin(id: String, enabled: Boolean, affectsConfig: Boolean) = runTask {
        if (native) {
            invoke("toggle_plugin", obj("id" to JsonPrimitive(id), "enabled" to JsonPrimitive(enabled)))
            if (affectsConfig) {
                invoke("reload_core")
            }
            reload()
        }
    }

    fun removePlugin(id: String, affectsConfig: Boolean) = runTask {
        if (native) {
            invoke("remove_plugin", obj("id" to JsonPrimitive(id)))
            if (affectsConfig) {
                invoke("reload_core")
            }
            reload()
        }
    }

    fun pluginLogin(
        pluginId: String,
        form: JsonObject,
        label: String = "",
        onError: ((String) -> Unit)? = null,
        done: () -> Unit,
    ) {
        if (busy) return
        busy = true
        if (label.isNotBlank()) importingLabel = label
        scope.launch {
            try {
                applyCommand(
                    "plugin_login",
                    obj("pluginId" to JsonPrimitive(pluginId), "form" to form),
                    onPrimaryDone = done
                )
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                val err = e.message?.ifBlank { null } ?: "插件导入失败"
                if (onError != null) onError(err) else message = err
            } finally {
                importingLabel = null
                updatingProfileId = null
                busy = false
            }
        }
    }

    fun exportLogs() {
        scope.launch {
            try {
                if (!native) {
                    message = "当前环境不支持导出日志"
                    return@launch
                }
                val res = invoke("export_logs").record()
                if (res.flag("saved")) {
                    val lines = res.text("lines").toIntOrNull() ?: 0
                    message = "已导出 $lines 条日志"
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                message = e.message?.ifBlank { null } ?: "导出日志失败"
            }
        }
    }

    fun pluginEditProfile(id: String, form: JsonObject, done: () -> Unit) = runTask {
        applyCommand(
            "plugin_edit_profile",
            obj("id" to JsonPrimitive(id), "form" to form),
            onPrimaryDone = done
        )
    }

    fun updateProfile(id: String) {
        if (busy) return
        busy = true
        updatingProfileId = id
        scope.launch {
            try {
                applyCommand("update_subscription", obj("id" to JsonPrimitive(id)))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                message = e.message ?: "更新订阅失败"
            } finally {
                updatingProfileId = null
                busy = false
            }
        }
    }

    fun switchProfile(id: String) {
        if (id == state.active || busy) return
        busy = true
        state = state.copy(active = id)
        delays.clear()
        scope.launch {
            try {
                if (native) {
                    invoke("set_active_subscription", obj("id" to JsonPrimitive(id)))
                    invoke("reload_core", obj("hot" to JsonPrimitive(true)))
                    reload()
                } else {
                    simulate("set_active_subscription", obj("id" to JsonPrimitive(id)))
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                message = e.message ?: "切换配置失败"
                runCatching { reload() }
            } finally {
                busy = false
            }
        }
    }

    fun refreshProvider(kind: String, name: String) = runTask {
        if (native) {
            invoke("refresh_provider", obj("kind" to JsonPrimitive(kind), "name" to JsonPrimitive(name)))
            reload()
            message = "已更新：$name"
        }
    }

    fun exportEncryptedBackup(password: String, onDone: () -> Unit = {}) = runTask {
        require(password.length >= 12) { "备份密码至少需要 12 个字符" }
        if (native) {
            val appearance = obj("theme" to JsonPrimitive(theme), "settings" to state.settings).toString()
            val encoded = invoke("make_backup", obj("password" to JsonPrimitive(password), "appearance" to JsonPrimitive(appearance))).str()
            val saved = invoke(
                "save_text_file",
                obj("defaultName" to JsonPrimitive("novaclash-backup.nova"), "content" to JsonPrimitive(encoded))
            ).str() == "true"
            if (saved) {
                message = "加密备份已导出"
                onDone()
            }
        } else {
            backupSettings()
            onDone()
        }
    }

    fun importEncryptedBackup(password: String, onDone: () -> Unit = {}) = runTask {
        require(password.length >= 12) { "备份密码至少需要 12 个字符" }
        val data = pickBackupFile()
        if (data.isBlank()) return@runTask
        if (native) {
            val res = invoke("restore_backup", obj("password" to JsonPrimitive(password), "data" to JsonPrimitive(data), "apply" to JsonPrimitive(true))).record()
            val added = res.text("added").toIntOrNull() ?: 0
            val appearanceStr = res.text("appearance")
            if (appearanceStr.isNotBlank()) {
                runCatching {
                    val appObj = Json.parseToJsonElement(appearanceStr).jsonObject
                    appObj.text("theme").toIntOrNull()?.takeIf { it in themes.indices }?.let { chooseTheme(it) }
                    appObj["settings"]?.jsonObject?.let { s ->
                        val patch = s.filterKeys { it !in setOf("systemProxyOwned", "systemProxyActive", "autoLaunchActive", "chain", "mode", "controllerPort", "mixedPort", "tun") }
                        if (patch.isNotEmpty()) invoke("update_settings", obj("patch" to JsonObject(patch)))
                    }
                }
            }
            reload()
            message = "备份已恢复，新增 $added 份配置"
            onDone()
        } else {
            restoreSettings(false)
            onDone()
        }
    }

    fun uploadWebDav(password: String, webdavPassword: String, onDone: () -> Unit = {}) = runTask {
        require(password.length >= 12) { "备份密码至少需要 12 个字符" }
        val baseUrl = state.settings.text("webdavUrl").trim().trimEnd('/')
        require(baseUrl.startsWith("https://")) { "请先填写有效的 HTTPS WebDAV 地址" }
        val fullAddress = if (baseUrl.endsWith(".nova")) baseUrl else "$baseUrl/novaclash-backup.nova"
        val user = state.settings.text("webdavUser").trim()
        if (native) {
            val appearance = obj("theme" to JsonPrimitive(theme), "settings" to state.settings).toString()
            val encoded = invoke("make_backup", obj("password" to JsonPrimitive(password), "appearance" to JsonPrimitive(appearance))).str()
            invoke("dav_transfer", obj(
                "address" to JsonPrimitive(fullAddress),
                "user" to JsonPrimitive(user),
                "password" to JsonPrimitive(webdavPassword),
                "data" to JsonPrimitive(encoded)
            ))
            message = "加密备份已上传至 WebDAV"
            onDone()
        } else {
            error("当前环境不支持 WebDAV 传输")
        }
    }

    fun restoreWebDav(password: String, webdavPassword: String, onDone: () -> Unit = {}) = runTask {
        require(password.length >= 12) { "备份密码至少需要 12 个字符" }
        val baseUrl = state.settings.text("webdavUrl").trim().trimEnd('/')
        require(baseUrl.startsWith("https://")) { "请先填写有效的 HTTPS WebDAV 地址" }
        val fullAddress = if (baseUrl.endsWith(".nova")) baseUrl else "$baseUrl/novaclash-backup.nova"
        val user = state.settings.text("webdavUser").trim()
        if (native) {
            val data = invoke("dav_transfer", obj(
                "address" to JsonPrimitive(fullAddress),
                "user" to JsonPrimitive(user),
                "password" to JsonPrimitive(webdavPassword)
            )).str()
            val res = invoke("restore_backup", obj("password" to JsonPrimitive(password), "data" to JsonPrimitive(data), "apply" to JsonPrimitive(true))).record()
            val added = res.text("added").toIntOrNull() ?: 0
            reload()
            message = "已从 WebDAV 恢复，新增 $added 份配置"
            onDone()
        } else {
            error("当前环境不支持 WebDAV 传输")
        }
    }

    fun toggleGroupExpanded(groupName: String): Boolean {
        val next = !(expandedGroups[groupName] == true)
        if (next) expandedGroups[groupName] = true else expandedGroups.remove(groupName)
        val arr = JsonArray(expandedGroups.keys.map { JsonPrimitive(it) })
        writeLocal("nova.expandedGroups.v1", arr.toString())
        return next
    }

    fun chooseTheme(index: Int) {
        if (writeLocal("nova.theme", index.toString())) theme = index
        else message = "无法保存主题设置"
    }

    private fun preview(data: JsonObject) {
        val items = data.rows("items")
        val current = items.find { it.text("id") == data.text("active") } ?: items.firstOrNull()
        val isRunning = if ("running" in data) data.flag("running") else current != null
        state = ClashSnapshot(
            running = isRunning,
            settings = data["settings"].record(),
            profiles = items, active = current?.text("id").orEmpty(),
            proxies = current?.get("nodes")?.record() ?: emptyObject,
            rules = current?.rows("entries").orEmpty(),
            connections = data.rows("connections")
        )
    }

    fun recheckIpSilently() {
        if (!native || ipLoading) return
        if (lastIpKey.isBlank()) {
            syncIp()
        } else {
            syncIp(force = true, silent = true)
        }
    }

    fun syncIp(force: Boolean = false, silent: Boolean = false) {
        if (!native) return
        val s = state
        val active = s.running
        val mode = s.settings.text("mode")
        val tunEnabled = s.settings.flag("tun")
        val selectionKey = s.groups.entries.joinToString("|") { "${it.key}=${it.value.record().text("now")}" }
        val key = "$active|$mode|$tunEnabled|${s.active}|$selectionKey"
        if (!force && key == lastIpKey) return
        lastIpKey = key
        val gen = ++ipGeneration
        ipJob?.cancel()
        if (!silent) {
            ipSnapshot = IpSnapshot("UN", "正在检测...", "", "", "检测中")
        }
        ipLoading = true
        ipJob = scope.launch {
            try {
                if (!silent && active) {
                    delay(if (tunEnabled) 900L else 250L)
                }
                val retryDelays = longArrayOf(800L, 1500L, 2500L)
                while (gen == ipGeneration) {
                    var detected: JsonObject? = null
                    for (attempt in 0..retryDelays.size) {
                        if (gen != ipGeneration) return@launch
                        val res = runCatching {
                            invoke("ip_detect", obj("useProxy" to JsonPrimitive(active))).record()
                        }.getOrNull()
                        val ip = res?.text("ip").orEmpty()
                        if (ip.isNotBlank()) {
                            detected = res
                            break
                        }
                        if (attempt < retryDelays.size) {
                            delay(retryDelays[attempt])
                        }
                    }
                    if (gen != ipGeneration) return@launch
                    val d = detected
                    if (d == null) {
                        if (!silent) {
                            ipSnapshot = IpSnapshot("UN", "检测失败", "", "", "请检查网络")
                        }
                        ipLoading = false
                        delay(15000L)
                        if (gen != ipGeneration) return@launch
                        ipLoading = true
                        continue
                    }
                    val ip = d.text("ip")
                    val cc = d.text("countryCode").ifBlank { "UN" }
                    val fallbackProvider = d.text("provider")
                    if (silent && ip == ipSnapshot.ip && ipSnapshot.ipType.isNotBlank() && ipSnapshot.purity.isNotBlank()) {
                        return@launch
                    }
                    ipSnapshot = IpSnapshot(
                        countryCode = cc,
                        ip = ip,
                        ipType = "",
                        purity = "",
                        provider = fallbackProvider.ifBlank { "检测中" }
                    )
                    val q = runCatching {
                        invoke(
                            "ip_quality",
                            obj("ip" to JsonPrimitive(ip), "useProxy" to JsonPrimitive(active))
                        ).record()
                    }.getOrNull()
                    if (gen != ipGeneration) return@launch
                    val qType = q?.text("ipType").orEmpty()
                    val qPurity = q?.text("purity").orEmpty()
                    val qProvider = q?.text("provider").orEmpty()
                    ipSnapshot = IpSnapshot(
                        countryCode = cc,
                        ip = ip,
                        ipType = qType.ifBlank { "住宅" },
                        purity = qPurity.ifBlank { "普通" },
                        provider = qProvider.ifBlank { fallbackProvider }.ifBlank { "未知提供商" }
                    )
                    return@launch
                }
            } finally {
                if (gen == ipGeneration) {
                    ipLoading = false
                }
            }
        }
    }

    private suspend fun reload() {
        if (!native) {
            val raw = readLocal(storageKey)
            preview(if (raw.isBlank()) defaultState() else Json.parseToJsonElement(raw).jsonObject)
            return
        }
        var statusObj = invoke("kernel_status").jsonObject
        var running = statusObj.flag("running")
        var startup = invoke("startup_status").jsonObject
        val settings = JsonObject(localPreferences() + invoke("get_settings").jsonObject)
        val profiles = invoke("list_subscriptions").jsonObject
        val items = profiles.rows("items")
        val plugins = runCatching { invoke("list_plugins").array().filterIsInstance<JsonObject>() }.getOrDefault(emptyList())
        runCatching { invoke("service_status").record() }.getOrNull()?.let(::applyServiceStatus)
        if (settings.flag("autoRun") && !running && !startup.flag("starting") && startup.text("error").isBlank() && items.isNotEmpty() && !autoStartAttempted) {
            autoStartAttempted = true
            try {
                invoke("start_kernel")
                statusObj = invoke("kernel_status").jsonObject
                running = statusObj.flag("running")
                startup = invoke("startup_status").jsonObject
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                val err = e.message.orEmpty()
                when {
                    err.contains("needs_service") -> needsService = true
                    err.contains("needs_elevation") -> needsElevation = true
                    else -> message = err.ifBlank { "内核自动启动失败" }
                }
            }
        }
        val uptimeSec = statusObj.text("uptime").toLongOrNull() ?: 0L
        val coreRunning = statusObj.flag("coreRunning") || running
        val next = ClashSnapshot(
            running = running,
            coreRunning = coreRunning,
            starting = startup.flag("starting"),
            startupError = startup.text("error"),
            uptimeSeconds = uptimeSec,
            settings = settings,
            profiles = items,
            active = profiles.text("active"),
            plugins = plugins
        )
        coreCheckedOnce = true
        if (coreRunning) {
            val proxyProviders = runCatching { invoke("list_providers", obj("kind" to JsonPrimitive("proxy"))).array().filterIsInstance<JsonObject>() }.getOrDefault(emptyList())
            val ruleProviders = runCatching { invoke("list_providers", obj("kind" to JsonPrimitive("rule"))).array().filterIsInstance<JsonObject>() }.getOrDefault(emptyList())
            val liveProxies = runCatching { invoke("proxies").record()["proxies"].record() }.getOrNull()
                ?: runCatching { invoke("profile_proxies").record()["proxies"].record() }.getOrDefault(emptyObject)
            val liveRules = runCatching { invoke("runtime_rules").array().filterIsInstance<JsonObject>() }.getOrNull()
                ?: runCatching { invoke("profile_rules").array().filterIsInstance<JsonObject>() }.getOrDefault(emptyList())
            val liveConnections = if (running) {
                runCatching { invoke("connections").record().rows("connections") }.getOrDefault(emptyList())
            } else {
                emptyList()
            }
            state = next.copy(
                proxies = liveProxies,
                rules = liveRules,
                connections = liveConnections,
                proxyProviders = proxyProviders,
                ruleProviders = ruleProviders
            )
            syncIp()
        } else {
            val fallbackProxies = runCatching {
                invoke("profile_proxies").record()["proxies"].record()
            }.getOrDefault(emptyObject)
            val fallbackRules = runCatching {
                invoke("profile_rules").array().filterIsInstance<JsonObject>()
            }.getOrDefault(emptyList())
            state = next.copy(proxies = fallbackProxies, rules = fallbackRules)
            syncIp()
        }
    }

    private fun runTask(action: suspend () -> Unit) {
        if (busy) return
        busy = true
        scope.launch {
            try { action() }
            catch (e: CancellationException) { throw e }
            catch (e: Throwable) { message = e.message ?: "操作失败" }
            finally { busy = false }
        }
    }

    suspend fun pollCoreStatus() {
        if (!native) return
        val statusObj = runCatching { invoke("kernel_status").jsonObject }.getOrNull() ?: return
        val startup = runCatching { invoke("startup_status").jsonObject }.getOrNull()
        val running = statusObj.flag("running")
        val coreRunning = statusObj.flag("coreRunning") || running
        val wasCoreRunning = state.coreRunning
        val uptimeSec = statusObj.text("uptime").toLongOrNull() ?: state.uptimeSeconds
        coreCheckedOnce = true
        state = state.copy(
            running = running,
            coreRunning = coreRunning,
            starting = startup?.flag("starting") ?: state.starting,
            startupError = startup?.text("error") ?: state.startupError,
            uptimeSeconds = uptimeSec
        )
        if (!wasCoreRunning && coreRunning && !busy) {
            runCatching { reload() }
        }
    }

    fun refresh() = runTask {
        reload()
        if (native && !updateCheckAttempted) {
            updateCheckAttempted = true
            checkUpdate(silent = true)
        }
    }

    fun chooseUpdateMirror(mirror: String) {
        if (mirror !in updateMirrors) return
        updateMirror = mirror
        writeLocal("nova.updateMirror.v1", mirror)
    }

    fun checkUpdate(silent: Boolean = false) {
        if (!native || checkingUpdate) return
        checkingUpdate = true
        scope.launch {
            try {
                val res = invoke("check_update").record()
                updateInfo = res
                val hasUpdate = res.flag("hasUpdate")
                if (hasUpdate) {
                    if (updateDownloadStatus == "error") {
                        updateDownloadStatus = "idle"
                        updateError = ""
                    }
                    updateDialogOpen = true
                } else if (!silent) {
                    val ver = res.text("currentVersion").ifBlank { "0.1.0-rc11" }
                    message = "当前已是最新版本 (v$ver)"
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                if (!silent) {
                    message = e.message?.ifBlank { null } ?: "检查更新失败，请检查网络连接"
                }
            } finally {
                checkingUpdate = false
            }
        }
    }

    fun startUpdateDownload() {
        val info = updateInfo ?: return
        val url = info.text("downloadUrl")
        val filename = info.text("assetName")
        if (url.isBlank() || filename.isBlank()) {
            updateError = "当前版本暂未找到适配当前平台的安装包，请前往 GitHub Releases 手动下载"
            updateDownloadStatus = "error"
            return
        }
        if (updateDownloadStatus == "downloading") return
        updatePollJob?.cancel()
        updateError = ""
        updateDownloadStatus = "downloading"
        updateDownloadedBytes = 0L
        updateTotalBytes = info.text("assetSize").toLongOrNull() ?: 0L
        updateSpeedBps = 0L
        updateFilePath = ""
        updatePollJob = scope.launch {
            try {
                invoke(
                    "download_update",
                    obj(
                        "url" to JsonPrimitive(url),
                        "filename" to JsonPrimitive(filename),
                        "mirror" to JsonPrimitive(updateMirror)
                    )
                )
                while (true) {
                    delay(300)
                    val p = invoke("update_progress").record()
                    val st = p.text("status").ifBlank { "idle" }
                    updateDownloadStatus = st
                    updateDownloadedBytes = p.text("downloaded").toLongOrNull() ?: 0L
                    val total = p.text("total").toLongOrNull() ?: 0L
                    if (total > 0L) updateTotalBytes = total
                    updateSpeedBps = p.text("speedBps").toLongOrNull() ?: 0L
                    updateFilePath = p.text("path")
                    updateError = p.text("error")
                    if (st == "ready" || st == "error" || st == "idle") break
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                updateDownloadStatus = "error"
                updateError = e.message?.ifBlank { null } ?: "下载更新失败"
            }
        }
    }

    fun installDownloadedUpdate() {
        val path = updateFilePath
        if (path.isBlank()) return
        scope.launch {
            try {
                invoke("install_update", obj("path" to JsonPrimitive(path)))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                message = e.message?.ifBlank { null } ?: "启动安装程序失败"
            }
        }
    }

    fun window(action: String) {
        scope.launch {
            try { invoke("plugin:window|$action", obj("label" to JsonPrimitive(windowLabel))) }
            catch (e: Exception) { message = e.message.orEmpty() }
        }
    }

    fun patch(key: String, value: JsonPrimitive) {
        // Optimistic update keeps switches snappy and avoids page dimming/flicker.
        if (!key.startsWith("network.")) {
            val prevSettings = state.settings
            state = state.copy(settings = prevSettings.changed(key, value))
            if (!isKernelRestartKey(key)) {
                scope.launch {
                    try {
                        if (native) {
                            val updated = invoke("update_settings", obj("patch" to obj(key to value))).record()
                            state = state.copy(settings = JsonObject(localPreferences() + updated))
                        } else {
                            simulate("update_settings", obj("patch" to obj(key to value)))
                        }
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Throwable) {
                        state = state.copy(settings = prevSettings)
                        val err = e.message.orEmpty()
                        when {
                            err.contains("needs_service") -> needsService = true
                            err.contains("needs_elevation") -> needsElevation = true
                            else -> message = err.ifBlank { "保存设置失败" }
                        }
                    }
                }
                return
            }
        }
        runTask {
            // Desktop accepts the entire network object, including fields outside the current page.
            if (key.startsWith("network.")) {
                val field = key.substringAfter('.')
                val encoded = when (field) {
                    "servers", "lanClients" -> JsonArray(value.content.lines().map { it.trim() }
                        .filter { it.isNotEmpty() }.distinct().map { JsonPrimitive(it) })
                    "policies", "hosts" -> buildJsonObject {
                        for (line in value.content.lines().filter { it.isNotBlank() }) {
                            val domain = line.substringBefore('=').trim()
                            val target = line.substringAfter('=', "").trim()
                            require(domain.isNotEmpty() && target.isNotEmpty()) { "请按“域名=地址”的格式逐行填写" }
                            put(domain, target)
                        }
                    }
                    "mtu" -> if (value.content.isBlank()) JsonNull else value
                    else -> value
                }
                val network = state.settings["network"].record().changed(field, encoded)
                require(!network.flag("shareLan") || network["lanClients"].array().isNotEmpty()) {
                    "请先填写允许访问的局域网设备地址"
                }
                require(network.text("dns") in listOf("", "profile") || network["servers"].array().isNotEmpty()) {
                    "请先填写至少一个 DNS 服务器地址"
                }
                applyCommand("update_settings", obj("patch" to obj("network" to network)))
            } else {
                applyCommand("update_settings", obj("patch" to obj(key to value)))
            }
        }
    }

    fun backupSettings() = runTask {
        val preferences = state.settings.filterKeys {
            it !in setOf("systemProxyOwned", "systemProxyActive", "autoLaunchActive", "chain", "mode", "controllerPort")
        }
        val backup = obj("theme" to JsonPrimitive(theme), "settings" to JsonObject(preferences))
        check(writeLocal(backupKey, backup.toString())) { "无法保存本地备份" }
        message = "设置已备份至本机"
    }

    fun restoreSettings(appearanceOnly: Boolean) = runTask {
        val raw = readLocal(backupKey)
        require(raw.isNotBlank()) { "尚未创建本地备份" }
        val backup = Json.parseToJsonElement(raw).jsonObject
        val appearance = setOf("themeColor", "tabAnimation", "liquidGlass")
        fun included(key: String) = !appearanceOnly || key in appearance
        val saved = backup.getValue("settings").jsonObject.filterKeys(::included)
        val index = backup.text("theme").toIntOrNull()
        require(index != null && index in themes.indices) { "主题设置无效" }
        if (native) {
            val patch = saved.filter { (key, value) -> state.settings[key] != value }
            if (patch.isNotEmpty()) applyCommand("update_settings", obj("patch" to JsonObject(patch)))
            reload()
        } else {
            val data = Json.parseToJsonElement(readLocal(storageKey).ifBlank { defaultState().toString() }).jsonObject
            val retained = state.settings.filterKeys { !included(it) || it in setOf("mode", "systemProxyOwned") }
            val restored = data.changed("settings", JsonObject(retained + saved))
            check(writeLocal(storageKey, restored.toString())) { "无法恢复本地设置" }
            preview(restored)
        }
        chooseTheme(index)
        if (theme == index) message = "设置已恢复"
    }

    fun add(raw: String, done: () -> Unit) = runTask {
        applyCommand("add_subscription", subscriptionLink(raw), onPrimaryDone = done)
    }

    fun localFile() = runTask {
        val file = pickYaml() ?: return@runTask
        applyCommand("save_profile_yaml", file)
    }

    fun execute(cmd: String, args: JsonObject = emptyObject) = runTask { applyCommand(cmd, args) }

    private fun estimateDelay(name: String): String {
        val base = when {
            name.contains("香港") -> 22
            name.contains("台湾") -> 34
            name.contains("新加坡") -> 42
            name.contains("日本") -> 48
            name.contains("美国") -> 142
            else -> 65
        }
        val jitter = ((name.hashCode() and 0x7fffffff) % 19) + ((nowEpochSeconds().toInt() and 7))
        return "${base + jitter} ms"
    }

    fun testSingle(name: String) {
        scope.launch {
            delays[name] = "..."
            try {
                if (native) {
                    val res = invoke("test_delay", obj("name" to JsonPrimitive(name))).str()
                    val ms = res.toLongOrNull()
                    delays[name] = if (ms == null || ms <= 0L) "超时" else "$ms ms"
                } else {
                    delay(180)
                    delays[name] = estimateDelay(name)
                }
            } catch (e: Throwable) {
                if (e is CancellationException) throw e
                val err = e.message.orEmpty()
                if (err.contains("测速超时") || err.contains("测速响应无效") || err.isBlank()) {
                    delays[name] = "超时"
                } else {
                    delays.remove(name)
                    message = err
                }
            }
        }
    }

    fun testGroup(names: List<String>) {
        if (names.isEmpty()) return
        scope.launch {
            val limiter = Semaphore(10)
            names.forEach { delays[it] = "..." }
            names.forEach { name ->
                launch {
                    limiter.withPermit {
                        try {
                            if (native) {
                                val res = invoke("test_delay", obj("name" to JsonPrimitive(name))).str()
                                val ms = res.toLongOrNull()
                                delays[name] = if (ms == null || ms <= 0L) "超时" else "$ms ms"
                            } else {
                                delay((120 + ((name.hashCode() and 0x7fffffff) % 240)).toLong())
                                delays[name] = estimateDelay(name)
                            }
                        } catch (e: Throwable) {
                            if (e is CancellationException) throw e
                            val err = e.message.orEmpty()
                            if (err.contains("测速超时") || err.contains("测速响应无效") || err.isBlank()) {
                                delays[name] = "超时"
                            } else {
                                delays.remove(name)
                                message = err
                            }
                        }
                    }
                }
            }
        }
    }

    private suspend fun applyCommand(cmd: String, args: JsonObject, onPrimaryDone: () -> Unit = {}) {
        if (cmd == "test_delay") {
            val name = args.text("name")
            val existing = state.proxies[name].record().rows("history").lastOrNull()?.text("delay")
            delays[name] = if (native) invoke(cmd, args).str() + " ms" else (existing ?: "28") + " ms"
            return
        }
        if (native) {
            val needsReload = cmd in listOf(
                "set_active_subscription", "update_subscription", "save_profile_yaml", "add_subscription", "remove_subscription", "plugin_login", "plugin_edit_profile"
            )
            val patchObj = if (cmd == "update_settings") args["patch"].record() else emptyObject
            val reloadForSetting = patchObj.keys.any(::isKernelRestartKey)
            var primarySucceeded = false
            try {
                invoke(cmd, args)
                primarySucceeded = true
                if (cmd in listOf("plugin_login", "add_subscription", "save_profile_yaml")) {
                    val profiles = runCatching { invoke("list_subscriptions").jsonObject }.getOrNull()
                    if (profiles != null) {
                        val activeId = profiles.text("active")
                        state = state.copy(
                            profiles = profiles.rows("items"),
                            active = activeId
                        )
                        if (activeId.isNotBlank()) {
                            updatingProfileId = activeId
                        }
                    }
                }
                importingLabel = null
                onPrimaryDone()
                if (needsReload) {
                    invoke("reload_core", obj("hot" to JsonPrimitive(true)))
                } else if (reloadForSetting) {
                    invoke("reload_core")
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                val err = e.message.orEmpty()
                if (err.contains("needs_service")) {
                    needsService = true
                    reload()
                    return
                }
                if (err.contains("needs_elevation")) {
                    needsElevation = true
                    reload()
                    return
                }
                if (primarySucceeded) reload()
                throw e
            } finally {
                if (cmd in listOf("plugin_login", "add_subscription", "save_profile_yaml")) {
                    updatingProfileId = null
                }
            }
            reload()
        } else {
            simulate(cmd, args)
            onPrimaryDone()
        }
        if (cmd.contains("subscription") || cmd == "save_profile_yaml") delays.clear()
    }

    private suspend fun simulate(cmd: String, args: JsonObject) {
        val items = state.profiles.toMutableList()
        var active = state.active
        var settings = state.settings
        var running = state.running
        var connections = state.connections.toMutableList()
        val id = args.text("id")
        when (cmd) {
            "start_kernel" -> running = true
            "stop_kernel" -> running = false
            "close_connection" -> connections.removeAll { it.text("id") == id }
            "update_settings" -> settings = JsonObject(settings + args["patch"].record())
            "set_mode" -> settings = settings.changed("mode", args.getValue("mode"))
            "set_active_subscription" -> active = id
            "remove_subscription" -> items.removeAll { it.text("id") == id }
            "edit_subscription" -> {
                val old = items.indexOfFirst { it.text("id") == id }
                if (old >= 0) {
                    val cur = items[old]
                    val nextName = args.text("name").trim().ifEmpty { cur.text("name") }
                    val nextUrl = args.text("url").trim()
                    items[old] = JsonObject(cur + mapOf(
                        "name" to JsonPrimitive(nextName),
                        "url" to JsonPrimitive(nextUrl),
                        "updatedAt" to JsonPrimitive(nowEpochSeconds().toLong())
                    ))
                }
            }
            "add_subscription", "save_profile_yaml", "update_subscription" -> {
                val old = items.indexOfFirst { it.text("id") == id }
                val info = items.getOrNull(old) ?: args
                val url = info.text("url")
                val body = if (cmd == "save_profile_yaml") args.text("yaml") else download(subscriptionLink(url).text("url"))
                val parsed = previewProfile(id.ifEmpty { newId() }, info.text("name"), url, body)
                val existing = items.getOrNull(old)
                val item = JsonObject(parsed + buildMap {
                    put("updatedAt", JsonPrimitive(nowEpochSeconds().toLong()))
                    if (existing != null) {
                        for (k in listOf("upload", "download", "total", "expire")) {
                            existing[k]?.let { put(k, it) }
                        }
                    }
                })
                if (old >= 0) items[old] = item else {
                    items.add(item)
                    active = item.text("id")
                }
            }
            "select_proxy" -> {
                val index = items.indexOfFirst { it.text("id") == active }
                val group = args.text("group")
                val node = state.proxies[group].record().changed("now", args.getValue("name"))
                val updated = state.proxies.changed(group, node)
                if (index >= 0) items[index] = items[index].changed("nodes", updated)
                else {
                    val data = buildJsonObject {
                        put("items", JsonArray(items)); put("active", active); put("settings", settings)
                        put("fallbackNodes", updated); put("fallbackEntries", JsonArray(state.rules))
                        put("connections", JsonArray(connections)); put("running", true)
                    }
                    check(writeLocal(storageKey, data.toString())) { "存储空间不足" }
                    preview(data)
                    return
                }
            }
            else -> error("操作暂不可用")
        }
        val data = buildJsonObject {
            put("items", JsonArray(items)); put("active", active); put("settings", settings)
            put("connections", JsonArray(connections))
            put("running", running)
        }
        check(writeLocal(storageKey, data.toString())) { "浏览器存储不可用或空间不足" }
        preview(data)
    }
}
