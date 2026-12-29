package com.novaclash.android

import android.content.Context
import android.util.Base64
import android.util.Log
import androidx.compose.runtime.Composable
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import org.yaml.snakeyaml.DumperOptions
import org.yaml.snakeyaml.LoaderOptions
import org.yaml.snakeyaml.Yaml
import org.yaml.snakeyaml.constructor.SafeConstructor
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URI
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.nio.charset.StandardCharsets
import java.util.UUID
import kotlin.coroutines.resume

interface RootUiRenderer {
    @Composable
    fun Content()
}

fun createRootUiRenderer(): RootUiRenderer =
    Class.forName("AndroidRootRendererImpl").getDeclaredConstructor().newInstance() as RootUiRenderer

interface AndroidVpnController {
    fun startVpn(configPath: String, dataDir: String, onResult: (Result<Unit>) -> Unit)
    fun stopVpn()
    fun isVpnRunning(): Boolean
}

interface AndroidActivityBridge {
    suspend fun pickDocument(mimeTypes: Array<String>): Pair<String, ByteArray>?
    suspend fun saveDocument(defaultName: String, content: String): Boolean
    fun installApk(path: String): Boolean
}

object AndroidBackend {
    private const val TAG = "NovaClashBackend"
    private const val CURRENT_VERSION = "0.1.0-rc10"
    private const val REPO_RELEASES_API = "https://api.github.com/repos/SmailPang/NovaClash/releases?per_page=10"
    const val CONTROLLER_HOST = "127.0.0.1"
    const val CONTROLLER_PORT = 47891
    const val DEFAULT_MIXED_PORT = 7890
    private const val MAX_LOG_ENTRIES = 500
    private const val MAX_TRAFFIC_SAMPLES = 60

    private val json = Json { ignoreUnknownKeys = true; isLenient = true }
    private val backendScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val coreMutex = Mutex()
    private val settingsLock = Any()
    private val subsLock = Any()
    private val logLock = Any()
    private val trafficLock = Any()

    @Volatile
    var appContext: Context? = null
        private set

    @Volatile
    var vpnController: AndroidVpnController? = null
        private set

    @Volatile
    var activityBridge: AndroidActivityBridge? = null
        private set

    @Volatile
    private var bgProcess: Process? = null

    @Volatile
    private var bgStartedAtMs: Long = 0L

    @Volatile
    private var vpnStartedAtMs: Long = 0L

    @Volatile
    private var starting: Boolean = false

    @Volatile
    private var startupError: String = ""

    private val logBuffer = ArrayDeque<JsonObject>(MAX_LOG_ENTRIES + 16)
    private var totalLogCount: Long = 0L
    private val logCursors = mutableMapOf<String, Long>()
    private val trafficSamples = ArrayDeque<JsonObject>(MAX_TRAFFIC_SAMPLES + 4)

    fun init(
        context: Context,
        vpnController: AndroidVpnController,
        activityBridge: AndroidActivityBridge,
    ) {
        val appCtx = context.applicationContext
        this.appContext = appCtx
        this.vpnController = vpnController
        this.activityBridge = activityBridge

        backendScope.launch {
            runCatching { seedGeoAssets(appCtx) }
                .onFailure {
                    Log.w(TAG, "Failed to seed geo assets", it)
                    appendLogLine("seedGeoAssets failed: ${it.message}", "error")
                }
            runCatching { ensureBackgroundCoreRunning() }
                .onFailure {
                    Log.w(TAG, "Failed to start background mihomo", it)
                    appendLogLine("ensureBackgroundCoreRunning failed: ${it.message}", "error")
                }
        }
    }

    fun requireContext(): Context =
        appContext ?: error("AndroidBackend not initialized")

    fun mihomoDir(): File = File(requireContext().filesDir, "mihomo").apply { mkdirs() }

    private fun subsDir(): File = File(requireContext().filesDir, "subscriptions").apply { mkdirs() }

    private fun settingsFile(): File = File(requireContext().filesDir, "settings.json")

    private fun subsIndexFile(): File = File(subsDir(), "index.json")

    private fun subYamlFile(id: String): File = File(subsDir(), "$id.yaml")

    fun mihomoBinary(): File = File(requireContext().applicationInfo.nativeLibraryDir, "libmihomo.so")

    private fun seedGeoAssets(context: Context) {
        val targetDir = File(context.filesDir, "mihomo").apply { mkdirs() }
        for (assetName in listOf("geoip.metadb", "GeoSite.dat")) {
            val dest = File(targetDir, assetName)
            if (dest.exists() && dest.length() >= 100_000L) continue
            runCatching {
                context.assets.open(assetName).use { input ->
                    val tmp = File(targetDir, "$assetName.tmp")
                    tmp.outputStream().use { out -> input.copyTo(out) }
                    if (tmp.length() > 0L) {
                        if (dest.exists()) dest.delete()
                        tmp.renameTo(dest)
                    } else {
                        tmp.delete()
                    }
                }
            }.onFailure {
                Log.w(TAG, "Asset $assetName copy failed: ${it.message}")
            }
        }
    }

    fun appendLogLine(line: String, level: String = "info") {
        val trimmed = line.trim()
        if (trimmed.isEmpty()) return
        val nowSec = System.currentTimeMillis() / 1000.0
        val entry = buildJsonObject {
            put("time", nowSec)
            put("level", level)
            put("message", trimmed)
        }
        synchronized(logLock) {
            totalLogCount++
            logBuffer.addLast(entry)
            while (logBuffer.size > MAX_LOG_ENTRIES) {
                logBuffer.removeFirst()
            }
        }
    }

    private fun defaultSettings(): JsonObject = buildJsonObject {
        put("mode", "rule")
        put("mixedPort", DEFAULT_MIXED_PORT)
        put("controllerPort", CONTROLLER_PORT)
        put("tun", true)
        put("systemProxy", false)
        put("delayTimeout", 5000)
        put("closeOnSwitch", true)
        put("autoRun", false)
        put("logLevel", "info")
        put("ipv6", false)
        put("allowLan", false)
    }

    private fun loadSettings(): JsonObject = synchronized(settingsLock) {
        val defaults = defaultSettings()
        val file = settingsFile()
        if (!file.exists()) return defaults
        val stored = runCatching {
            json.parseToJsonElement(file.readText(StandardCharsets.UTF_8)).jsonObject
        }.getOrNull() ?: return defaults
        JsonObject(defaults + stored)
    }

    private val configWriteLock = Any()

    private fun writeTextAtomic(dest: File, content: String) = synchronized(configWriteLock) {
        dest.parentFile?.mkdirs()
        val tmp = File(dest.parentFile, "${dest.name}.${UUID.randomUUID()}.tmp")
        tmp.writeText(content, StandardCharsets.UTF_8)
        if (!tmp.renameTo(dest)) {
            tmp.copyTo(dest, overwrite = true)
            tmp.delete()
        }
    }

    private fun saveSettings(updated: JsonObject) = synchronized(settingsLock) {
        writeTextAtomic(settingsFile(), updated.toString())
    }

    private fun loadSubsIndex(): JsonObject = synchronized(subsLock) {
        val file = subsIndexFile()
        if (!file.exists()) {
            return buildJsonObject {
                put("active", "")
                put("items", JsonArray(emptyList()))
            }
        }
        runCatching {
            json.parseToJsonElement(file.readText(StandardCharsets.UTF_8)).jsonObject
        }.getOrElse {
            buildJsonObject {
                put("active", "")
                put("items", JsonArray(emptyList()))
            }
        }
    }

    private fun saveSubsIndex(index: JsonObject) = synchronized(subsLock) {
        writeTextAtomic(subsIndexFile(), index.toString())
    }

    private fun activeSubId(): String = loadSubsIndex().jText("active")

    private fun activeYamlText(): String? {
        val id = activeSubId()
        if (id.isBlank()) return null
        val f = subYamlFile(id)
        return if (f.exists()) runCatching { f.readText(StandardCharsets.UTF_8) }.getOrNull() else null
    }

    private fun newSafeYaml(): Yaml {
        val opts = LoaderOptions().apply {
            codePointLimit = 16 * 1024 * 1024
            maxAliasesForCollections = 2000
            nestingDepthLimit = 128
            isAllowDuplicateKeys = true
        }
        return Yaml(SafeConstructor(opts))
    }

    private fun newDumperYaml(): Yaml {
        val opts = DumperOptions().apply {
            defaultFlowStyle = DumperOptions.FlowStyle.BLOCK
            isPrettyFlow = true
            width = 4096
        }
        return Yaml(opts)
    }

    @Suppress("UNCHECKED_CAST")
    fun parseYamlToMutableMap(source: String): MutableMap<String, Any?> {
        val loaded = newSafeYaml().load<Any?>(source)
        return when (loaded) {
            is Map<*, *> -> {
                val out = LinkedHashMap<String, Any?>()
                for ((k, v) in loaded) {
                    if (k != null) out[k.toString()] = v
                }
                out
            }
            else -> LinkedHashMap()
        }
    }

    fun buildRuntimeConfig(forVpn: Boolean, tunFd: Int? = null): File {
        val settings = loadSettings()
        val rawYaml = activeYamlText()
        val doc: MutableMap<String, Any?> = if (!rawYaml.isNullOrBlank()) {
            runCatching { parseYamlToMutableMap(rawYaml) }.getOrElse { LinkedHashMap() }
        } else {
            LinkedHashMap()
        }

        val mixedPort = settings.jInt("mixedPort", DEFAULT_MIXED_PORT)
        val mode = settings.jText("mode").ifBlank { "rule" }
        val logLevel = settings.jText("logLevel").ifBlank { "info" }
        val ipv6 = settings.jFlag("ipv6")
        val allowLan = settings.jFlag("allowLan")

        doc.remove("port")
        doc.remove("socks-port")
        doc.remove("redir-port")
        doc.remove("tproxy-port")
        doc["mixed-port"] = mixedPort
        doc["allow-lan"] = allowLan
        doc["mode"] = mode
        doc["log-level"] = logLevel
        doc["ipv6"] = ipv6
        doc["external-controller"] = "$CONTROLLER_HOST:$CONTROLLER_PORT"
        doc["secret"] = ""
        doc["geodata-mode"] = false
        doc["find-process-mode"] = "off"

        if (!doc.containsKey("proxies")) {
            doc["proxies"] = emptyList<Any>()
        }
        if (!doc.containsKey("proxy-groups")) {
            doc["proxy-groups"] = emptyList<Any>()
        }
        if (!doc.containsKey("rules")) {
            doc["rules"] = listOf("MATCH,DIRECT")
        }

        // Android lacks /etc/resolv.conf, so Mihomo MUST always have explicit DNS servers
        // (both for background delay tests and when VPN TUN is active).
        val androidBootstrapDns = listOf("223.5.5.5", "119.29.29.29")
        val androidDohDns = listOf("https://223.5.5.5/dns-query", "https://1.12.12.12/dns-query")
        val existingDnsRaw = doc["dns"] as? Map<*, *>
        val dnsMap = LinkedHashMap<String, Any?>()
        if (existingDnsRaw != null) {
            for ((k, v) in existingDnsRaw) {
                if (k != null) dnsMap[k.toString()] = v
            }
        }
        fun sanitizeDnsList(raw: Any?, fallback: List<String>): List<String> {
            val list = (raw as? List<*>)
                ?.mapNotNull { it?.toString()?.trim() }
                ?.filter { it.isNotBlank() && !it.equals("system", ignoreCase = true) }
                .orEmpty()
            return if (list.isNotEmpty()) list else fallback
        }
        dnsMap["enable"] = true
        dnsMap["ipv6"] = ipv6
        dnsMap["default-nameserver"] = sanitizeDnsList(dnsMap["default-nameserver"], androidBootstrapDns)
        dnsMap["proxy-server-nameserver"] = sanitizeDnsList(dnsMap["proxy-server-nameserver"], androidDohDns)
        dnsMap["direct-nameserver"] = sanitizeDnsList(dnsMap["direct-nameserver"], androidDohDns)
        dnsMap["nameserver"] = sanitizeDnsList(dnsMap["nameserver"], androidDohDns)
        if (forVpn) {
            if (dnsMap["enhanced-mode"] == null) dnsMap["enhanced-mode"] = "fake-ip"
            if (dnsMap["fake-ip-range"] == null) dnsMap["fake-ip-range"] = "198.18.0.1/16"
        } else {
            dnsMap.remove("listen")
        }
        doc["dns"] = dnsMap

        if (forVpn) {
            val tunMap = LinkedHashMap<String, Any?>()
            tunMap["enable"] = true
            tunMap["device"] = "utun"
            tunMap["stack"] = "gvisor"
            tunMap["mtu"] = 9000
            tunMap["inet4-address"] = listOf("172.19.0.1/30")
            tunMap["inet6-address"] = listOf("fdfe:dcba:9876::1/126")
            tunMap["auto-route"] = false
            tunMap["auto-detect-interface"] = false
            tunMap["dns-hijack"] = listOf("any:53", "tcp://any:53")
            if (tunFd != null && tunFd >= 0) {
                tunMap["file-descriptor"] = tunFd
            }
            doc["tun"] = tunMap
        } else {
            doc["tun"] = linkedMapOf("enable" to false)
        }

        val outFile = File(mihomoDir(), "runtime-config.yaml")
        writeTextAtomic(outFile, newDumperYaml().dump(doc))
        return outFile
    }

    fun injectTunFdIntoConfig(configPath: String, tunFd: Int): File {
        val file = File(configPath)
        val doc = if (file.exists()) {
            runCatching { parseYamlToMutableMap(file.readText(StandardCharsets.UTF_8)) }
                .getOrElse { LinkedHashMap() }
        } else {
            LinkedHashMap()
        }
        val tunMap = LinkedHashMap<String, Any?>()
        val existingTun = doc["tun"] as? Map<*, *>
        if (existingTun != null) {
            for ((k, v) in existingTun) {
                if (k != null) tunMap[k.toString()] = v
            }
        }
        tunMap["enable"] = true
        tunMap["device"] = "utun"
        tunMap["stack"] = "gvisor"
        tunMap["mtu"] = 9000
        tunMap["inet4-address"] = listOf("172.19.0.1/30")
        tunMap["inet6-address"] = listOf("fdfe:dcba:9876::1/126")
        tunMap["auto-route"] = false
        tunMap["auto-detect-interface"] = false
        tunMap["dns-hijack"] = listOf("any:53", "tcp://any:53")
        tunMap["file-descriptor"] = tunFd
        doc["tun"] = tunMap
        writeTextAtomic(file, newDumperYaml().dump(doc))
        return file
    }

    private fun isBgProcessAlive(): Boolean {
        val p = bgProcess ?: return false
        return runCatching { p.isAlive }.getOrDefault(false)
    }

    private fun isVpnActive(): Boolean = vpnController?.isVpnRunning() == true

    private fun isCoreAlive(): Boolean = isVpnActive() || isBgProcessAlive()

    private fun stopBackgroundCoreLocked() {
        val p = bgProcess
        bgProcess = null
        bgStartedAtMs = 0L
        if (p != null) {
            runCatching { p.destroy() }
            runCatching {
                if (p.isAlive) p.destroyForcibly()
            }
        }
    }

    private suspend fun ensureBackgroundCoreRunning() = coreMutex.withLock {
        if (isVpnActive() || isBgProcessAlive()) return@withLock
        val bin = mihomoBinary()
        if (!bin.exists()) {
            startupError = "未找到内核二进制文件 libmihomo.so"
            appendLogLine("mihomo binary missing at ${bin.absolutePath}", "error")
            return@withLock
        }
        val dataDir = mihomoDir()
        val configFile = buildRuntimeConfig(forVpn = false)
        startBackgroundProcessLocked(bin, dataDir, configFile)
    }

    private suspend fun startBackgroundProcessLocked(bin: File, dataDir: File, configFile: File) {
        stopBackgroundCoreLocked()
        val pb = ProcessBuilder(
            bin.absolutePath,
            "-d", dataDir.absolutePath,
            "-f", configFile.absolutePath
        ).apply {
            directory(dataDir)
            redirectErrorStream(true)
        }
        val proc = pb.start()
        bgProcess = proc
        bgStartedAtMs = System.currentTimeMillis()
        startupError = ""
        backendScope.launch {
            runCatching {
                BufferedReader(InputStreamReader(proc.inputStream, StandardCharsets.UTF_8)).use { reader ->
                    var line: String?
                    while (reader.readLine().also { line = it } != null) {
                        appendLogLine(line.orEmpty())
                    }
                }
            }
        }
        waitForControllerReady(timeoutMs = 8000L)
    }

    private suspend fun waitForControllerReady(timeoutMs: Long): Boolean {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline) {
            val ok = runCatching {
                controllerRequest("GET", "/version", null, timeoutMs = 600)
                true
            }.getOrDefault(false)
            if (ok) return true
            delay(150L)
        }
        return false
    }

    fun onVpnStoppedExternally() {
        vpnStartedAtMs = 0L
        backendScope.launch {
            runCatching { ensureBackgroundCoreRunning() }
        }
    }

    private suspend fun controllerRequest(
        method: String,
        path: String,
        body: String? = null,
        timeoutMs: Int = 5000,
    ): String = withContext(Dispatchers.IO) {
        val url = URL("http://$CONTROLLER_HOST:$CONTROLLER_PORT$path")
        val conn = (url.openConnection(Proxy.NO_PROXY) as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = timeoutMs
            readTimeout = timeoutMs
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Connection", "close")
            if (body != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
            }
        }
        try {
            if (body != null) {
                conn.outputStream.use { it.write(body.toByteArray(StandardCharsets.UTF_8)) }
            }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.bufferedReader(StandardCharsets.UTF_8)?.use { it.readText() }.orEmpty()
            if (code !in 200..299) {
                error("Controller HTTP $code: $text")
            }
            text
        } finally {
            conn.disconnect()
        }
    }

    private suspend fun controllerStreamFirstLine(path: String, timeoutMs: Int = 1500): String? =
        withContext(Dispatchers.IO) {
            val url = URL("http://$CONTROLLER_HOST:$CONTROLLER_PORT$path")
            val conn = (url.openConnection(Proxy.NO_PROXY) as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = timeoutMs
                readTimeout = timeoutMs
            }
            try {
                if (conn.responseCode !in 200..299) return@withContext null
                BufferedReader(InputStreamReader(conn.inputStream, StandardCharsets.UTF_8)).use { it.readLine() }
            } catch (_: Throwable) {
                null
            } finally {
                conn.disconnect()
            }
        }

    suspend fun dispatch(cmd: String, args: JsonObject): JsonElement = when (cmd) {
        "kernel_status" -> {
            val vpnRunning = isVpnActive()
            val coreRunning = vpnRunning || isBgProcessAlive()
            val nowMs = System.currentTimeMillis()
            val uptimeSec = if (vpnRunning && vpnStartedAtMs > 0L) {
                ((nowMs - vpnStartedAtMs) / 1000L).coerceAtLeast(0L)
            } else {
                0L
            }
            buildJsonObject {
                put("running", vpnRunning)
                put("coreRunning", coreRunning)
                put("uptime", uptimeSec)
            }
        }

        "startup_status" -> buildJsonObject {
            put("starting", starting)
            put("error", startupError)
        }

        "start_kernel" -> {
            val controller = vpnController ?: error("VPN 控制器未就绪")
            coreMutex.withLock {
                if (controller.isVpnRunning()) return@withLock
                starting = true
                startupError = ""
                try {
                    stopBackgroundCoreLocked()
                    val configFile = buildRuntimeConfig(forVpn = true)
                    val dataDir = mihomoDir()
                    val result = suspendCancellableCoroutine<Result<Unit>> { cont ->
                        controller.startVpn(configFile.absolutePath, dataDir.absolutePath) { res ->
                            if (cont.isActive) cont.resume(res)
                        }
                    }
                    result.getOrThrow()
                    vpnStartedAtMs = System.currentTimeMillis()
                    waitForControllerReady(timeoutMs = 3500L)
                } catch (e: Throwable) {
                    startupError = e.message ?: "启动 VPN 失败"
                    runCatching {
                        val bin = mihomoBinary()
                        if (bin.exists()) {
                            startBackgroundProcessLocked(bin, mihomoDir(), buildRuntimeConfig(forVpn = false))
                        }
                    }
                    throw e
                } finally {
                    starting = false
                }
            }
            JsonPrimitive(true)
        }

        "stop_kernel" -> {
            coreMutex.withLock {
                vpnController?.stopVpn()
                vpnStartedAtMs = 0L
                delay(250L)
                val bin = mihomoBinary()
                if (bin.exists()) {
                    runCatching {
                        startBackgroundProcessLocked(bin, mihomoDir(), buildRuntimeConfig(forVpn = false))
                    }
                }
            }
            JsonPrimitive(true)
        }

        "reload_core" -> {
            val hot = args.jFlag("hot")
            coreMutex.withLock {
                val vpnRunning = isVpnActive()
                val configFile = buildRuntimeConfig(forVpn = vpnRunning)
                if (hot && isCoreAlive()) {
                    val body = buildJsonObject { put("path", configFile.absolutePath) }.toString()
                    val reloaded = runCatching {
                        controllerRequest("PUT", "/configs?force=true", body, timeoutMs = 4000)
                        true
                    }.getOrDefault(false)
                    if (reloaded) return@withLock
                }
                if (vpnRunning) {
                    val controller = vpnController
                    if (controller != null) {
                        controller.stopVpn()
                        delay(250L)
                        val res = suspendCancellableCoroutine<Result<Unit>> { cont ->
                            controller.startVpn(configFile.absolutePath, mihomoDir().absolutePath) { r ->
                                if (cont.isActive) cont.resume(r)
                            }
                        }
                        res.getOrThrow()
                        vpnStartedAtMs = System.currentTimeMillis()
                        waitForControllerReady(timeoutMs = 8000L)
                    }
                } else {
                    val bin = mihomoBinary()
                    if (bin.exists()) {
                        startBackgroundProcessLocked(bin, mihomoDir(), configFile)
                    }
                }
            }
            JsonPrimitive(true)
        }

        "get_settings" -> loadSettings()

        "update_settings" -> {
            val patch = args["patch"] as? JsonObject ?: JsonObject(emptyMap())
            val merged = JsonObject(loadSettings() + patch)
            saveSettings(merged)
            patch["mode"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }?.let { mode ->
                if (isCoreAlive()) {
                    runCatching {
                        controllerRequest("PATCH", "/configs", buildJsonObject { put("mode", mode) }.toString())
                    }
                }
            }
            merged
        }

        "set_mode" -> {
            val mode = args.jText("mode").ifBlank { "rule" }
            val merged = JsonObject(loadSettings() + ("mode" to JsonPrimitive(mode)))
            saveSettings(merged)
            if (isCoreAlive()) {
                runCatching {
                    controllerRequest("PATCH", "/configs", buildJsonObject { put("mode", mode) }.toString())
                }
            }
            merged
        }

        "list_subscriptions" -> loadSubsIndex()

        "add_subscription" -> {
            val url = args.jText("url").trim()
            require(url.isNotBlank()) { "订阅地址不能为空" }
            val hostName = runCatching { URI(url).host }.getOrNull().orEmpty().ifBlank { "新订阅" }
            val requestedName = args.jText("name").trim()
            val fetched = downloadSubscriptionWithHeaders(url)
            val resolvedName = when {
                requestedName.isNotBlank() && requestedName != hostName -> requestedName
                !fetched.title.isNullOrBlank() -> fetched.title
                else -> hostName
            }
            val id = UUID.randomUUID().toString()
            val item = saveSubscriptionYaml(id, resolvedName, url, fetched.body, fetched.userInfo, existing = null)
            item
        }

        "update_subscription" -> {
            val id = args.jText("id").trim()
            require(id.isNotBlank()) { "订阅 ID 无效" }
            val index = loadSubsIndex()
            val items = index["items"].jArr().filterIsInstance<JsonObject>()
            val existing = items.find { it.jText("id") == id } ?: error("未找到该订阅")
            val pluginId = existing.jText("pluginId").trim()
            if (pluginId.isNotBlank()) {
                val plugin = AndroidPluginRuntime.findPlugin(pluginId) ?: error("关联插件已卸载")
                require(plugin.jFlag("enabled")) { "关联插件已禁用，请先在插件页启用" }
                val mixedPort = loadSettings().jInt("mixedPort", DEFAULT_MIXED_PORT)
                val out = AndroidPluginRuntime.executeHook(
                    plugin = plugin,
                    hookName = "onRefresh",
                    arg = JsonPrimitive(existing.jText("pluginAccount")),
                    mixedPort = mixedPort
                )
                val yaml = out.jText("yaml")
                require(yaml.isNotBlank()) { "插件未返回 yaml 配置" }
                val nextName = existing.jText("name").ifBlank { out.jText("name").ifBlank { plugin.jText("name") } }
                saveSubscriptionYaml(
                    id = id,
                    name = nextName,
                    url = "",
                    rawBody = yaml,
                    userInfoHeader = null,
                    existing = existing,
                    pluginId = pluginId,
                    pluginAccount = existing.jText("pluginAccount"),
                    trafficOverride = out
                )
            } else {
                val url = existing.jText("url").trim()
                require(url.isNotBlank()) { "本地配置不支持远程更新" }
                val (body, userInfoHeader) = downloadWithHeaders(url)
                saveSubscriptionYaml(id, existing.jText("name"), url, body, userInfoHeader, existing = existing)
            }
        }

        "save_profile_yaml" -> {
            val rawName = args.jText("name").trim().ifBlank { "本地配置" }
            val cleanName = rawName.removeSuffix(".yaml").removeSuffix(".yml")
            val yamlBody = args.jText("yaml")
            require(yamlBody.isNotBlank()) { "YAML 内容为空" }
            val id = args.jText("id").ifBlank { UUID.randomUUID().toString() }
            saveSubscriptionYaml(id, cleanName, "", yamlBody, null, existing = null)
        }

        "remove_subscription" -> {
            val id = args.jText("id").trim()
            val index = loadSubsIndex()
            val items = index["items"].jArr().filterIsInstance<JsonObject>().filterNot { it.jText("id") == id }
            val prevActive = index.jText("active")
            val nextActive = if (prevActive == id) items.firstOrNull()?.jText("id").orEmpty() else prevActive
            runCatching { subYamlFile(id).delete() }
            saveSubsIndex(buildJsonObject {
                put("active", nextActive)
                put("items", JsonArray(items))
            })
            JsonPrimitive(true)
        }

        "set_active_subscription" -> {
            val id = args.jText("id").trim()
            val index = loadSubsIndex()
            val items = index["items"].jArr().filterIsInstance<JsonObject>()
            require(items.any { it.jText("id") == id }) { "未找到指定配置" }
            saveSubsIndex(buildJsonObject {
                put("active", id)
                put("items", JsonArray(items))
            })
            JsonPrimitive(true)
        }

        "edit_subscription" -> {
            val id = args.jText("id").trim()
            val index = loadSubsIndex()
            val items = index["items"].jArr().filterIsInstance<JsonObject>().toMutableList()
            val idx = items.indexOfFirst { it.jText("id") == id }
            if (idx >= 0) {
                val cur = items[idx]
                val nextName = args.jText("name").trim().ifBlank { cur.jText("name") }
                val nextUrl = args.jText("url").trim()
                items[idx] = JsonObject(
                    cur + mapOf(
                        "name" to JsonPrimitive(nextName),
                        "url" to JsonPrimitive(nextUrl),
                        "updatedAt" to JsonPrimitive(System.currentTimeMillis() / 1000L)
                    )
                )
                saveSubsIndex(buildJsonObject {
                    put("active", index.jText("active"))
                    put("items", JsonArray(items))
                })
            }
            JsonPrimitive(true)
        }

        "proxies" -> {
            val raw = controllerRequest("GET", "/proxies")
            json.parseToJsonElement(raw)
        }

        "profile_proxies" -> {
            val raw = activeYamlText()
            if (raw.isNullOrBlank()) {
                buildJsonObject { put("proxies", JsonObject(emptyMap())) }
            } else {
                val parsed = runCatching { previewProfileInternal("active", "", "", raw) }.getOrNull()
                val nodes = parsed?.get("nodes") as? JsonObject ?: JsonObject(emptyMap())
                buildJsonObject { put("proxies", nodes) }
            }
        }

        "select_proxy" -> {
            val group = args.jText("group")
            val name = args.jText("name")
            require(group.isNotBlank() && name.isNotBlank()) { "策略组或节点名不能为空" }
            val encoded = URLEncoder.encode(group, "UTF-8").replace("+", "%20")
            controllerRequest("PUT", "/proxies/$encoded", buildJsonObject { put("name", name) }.toString())
            JsonPrimitive(true)
        }

        "test_delay" -> {
            val name = args.jText("name")
            require(name.isNotBlank()) { "节点名不能为空" }
            if (!isCoreAlive()) {
                runCatching { ensureBackgroundCoreRunning() }
                    .onFailure { appendLogLine("test_delay ensureCore failed: ${it.message}", "error") }
            }
            val timeout = loadSettings().jInt("delayTimeout", 5000).coerceIn(1000, 15000)
            val encodedName = URLEncoder.encode(name, "UTF-8").replace("+", "%20")
            val testUrl = URLEncoder.encode("https://www.gstatic.com/generate_204", "UTF-8")
            val raw = try {
                controllerRequest(
                    "GET",
                    "/proxies/$encodedName/delay?timeout=$timeout&url=$testUrl",
                    timeoutMs = timeout + 2000
                )
            } catch (t: Throwable) {
                appendLogLine("test_delay($name) failed: ${t.message}", "warning")
                error("测速超时")
            }
            val obj = runCatching { json.parseToJsonElement(raw).jsonObject }.getOrNull()
            val delayVal = obj?.get("delay")?.jsonPrimitive?.longOrNull ?: error("测速响应无效")
            JsonPrimitive(delayVal)
        }

        "runtime_rules" -> {
            val raw = controllerRequest("GET", "/rules")
            val arr = json.parseToJsonElement(raw).jsonObject["rules"].jArr().filterIsInstance<JsonObject>()
            buildJsonArray {
                for (r in arr) {
                    add(buildJsonObject {
                        put("kind", r.jText("type"))
                        put("value", r.jText("payload"))
                        put("policy", r.jText("proxy"))
                    })
                }
            }
        }

        "profile_rules" -> {
            val raw = activeYamlText()
            if (raw.isNullOrBlank()) {
                JsonArray(emptyList())
            } else {
                val parsed = runCatching { previewProfileInternal("active", "", "", raw) }.getOrNull()
                parsed?.get("entries") ?: JsonArray(emptyList())
            }
        }

        "connections" -> {
            val raw = controllerRequest("GET", "/connections")
            json.parseToJsonElement(raw)
        }

        "close_connection" -> {
            val id = args.jText("id")
            if (id.isNotBlank()) {
                val encoded = URLEncoder.encode(id, "UTF-8").replace("+", "%20")
                controllerRequest("DELETE", "/connections/$encoded")
            }
            JsonPrimitive(true)
        }

        "traffic" -> {
            val line = if (isCoreAlive()) controllerStreamFirstLine("/traffic", timeoutMs = 1200) else null
            val parsed = line?.let { runCatching { json.parseToJsonElement(it).jsonObject }.getOrNull() }
            val down = parsed?.get("down")?.jsonPrimitive?.doubleOrNull ?: 0.0
            val up = parsed?.get("up")?.jsonPrimitive?.doubleOrNull ?: 0.0
            val pt = buildJsonObject {
                put("download", down)
                put("upload", up)
            }
            val samplesSnapshot = synchronized(trafficLock) {
                trafficSamples.addLast(pt)
                while (trafficSamples.size > MAX_TRAFFIC_SAMPLES) trafficSamples.removeFirst()
                trafficSamples.toList()
            }
            buildJsonObject {
                put("download", down)
                put("upload", up)
                put("samples", JsonArray(samplesSnapshot))
            }
        }

        "memory_usage" -> {
            val rt = Runtime.getRuntime()
            val appBytes = (rt.totalMemory() - rt.freeMemory()).coerceAtLeast(0L)
            val line = if (isCoreAlive()) controllerStreamFirstLine("/memory", timeoutMs = 1200) else null
            val parsed = line?.let { runCatching { json.parseToJsonElement(it).jsonObject }.getOrNull() }
            val coreBytes = parsed?.get("inuse")?.jsonPrimitive?.longOrNull ?: 0L
            buildJsonObject {
                put("appBytes", appBytes)
                put("coreBytes", coreBytes)
            }
        }

        "list_providers" -> {
            val kind = args.jText("kind")
            val endpoint = if (kind == "rule") "/providers/rules" else "/providers/proxies"
            val raw = runCatching { controllerRequest("GET", endpoint, timeoutMs = 2500) }.getOrNull()
            if (raw.isNullOrBlank()) {
                JsonArray(emptyList())
            } else {
                val providersObj = runCatching {
                    json.parseToJsonElement(raw).jsonObject["providers"]?.jsonObject
                }.getOrNull() ?: JsonObject(emptyMap())
                buildJsonArray {
                    for ((name, value) in providersObj) {
                        val p = value as? JsonObject ?: continue
                        val vehicle = p.jText("vehicleType")
                        if (vehicle.equals("Compatible", ignoreCase = true)) continue
                        add(JsonObject(p + ("name" to JsonPrimitive(name))))
                    }
                }
            }
        }

        "refresh_provider" -> {
            val kind = args.jText("kind")
            val name = args.jText("name")
            val encoded = URLEncoder.encode(name, "UTF-8").replace("+", "%20")
            val endpoint = if (kind == "rule") "/providers/rules/$encoded" else "/providers/proxies/$encoded"
            controllerRequest("PUT", endpoint, timeoutMs = 15000)
            JsonPrimitive(true)
        }

        "list_plugins" -> AndroidPluginRuntime.listPlugins()

        "import_plugin" -> AndroidPluginRuntime.importPlugin(
            filename = args.jText("name"),
            contentBase64 = args.jText("contentBase64")
        )

        "toggle_plugin" -> AndroidPluginRuntime.togglePlugin(
            id = args.jText("id"),
            enabled = args.jFlag("enabled")
        )

        "remove_plugin" -> JsonPrimitive(AndroidPluginRuntime.removePlugin(args.jText("id")))

        "plugin_login" -> {
            val pluginId = args.jText("pluginId").trim()
            val form = args["form"] as? JsonObject ?: JsonObject(emptyMap())
            val plugin = AndroidPluginRuntime.findPlugin(pluginId) ?: error("插件不存在")
            require(plugin.jFlag("enabled")) { "插件已禁用，请先在插件页启用" }
            require(plugin.jText("kind") == "js-plugin") { "该插件不是可扩展脚本包" }
            val mixedPort = loadSettings().jInt("mixedPort", DEFAULT_MIXED_PORT)
            val out = AndroidPluginRuntime.executeHook(plugin, "onLogin", form, mixedPort)
            val yaml = out.jText("yaml")
            require(yaml.isNotBlank()) { "插件未返回 yaml 配置" }
            val accountId = out.jText("accountId").trim().ifBlank {
                form.jText("email").trim().ifBlank {
                    form.jText("username").trim().ifBlank { UUID.randomUUID().toString() }
                }
            }
            val name = out.jText("name").trim().ifBlank { plugin.jText("name").ifBlank { "插件订阅" } }
            val index = loadSubsIndex()
            val existing = index["items"].jArr().filterIsInstance<JsonObject>().find {
                it.jText("pluginId") == pluginId && it.jText("pluginAccount") == accountId
            }
            val subId = existing?.jText("id")?.ifBlank { null } ?: UUID.randomUUID().toString()
            saveSubscriptionYaml(
                id = subId,
                name = name,
                url = "",
                rawBody = yaml,
                userInfoHeader = null,
                existing = existing,
                pluginId = pluginId,
                pluginAccount = accountId,
                trafficOverride = out
            )
        }

        "plugin_edit_profile" -> {
            val id = args.jText("id").trim()
            val form = args["form"] as? JsonObject ?: JsonObject(emptyMap())
            val index = loadSubsIndex()
            val items = index["items"].jArr().filterIsInstance<JsonObject>().toMutableList()
            val idx = items.indexOfFirst { it.jText("id") == id }
            require(idx >= 0) { "配置不存在" }
            val cur = items[idx]
            val nextName = form.jText("name").trim().ifBlank { cur.jText("name") }
            val updated = JsonObject(
                cur + mapOf(
                    "name" to JsonPrimitive(nextName),
                    "updatedAt" to JsonPrimitive(System.currentTimeMillis() / 1000L)
                )
            )
            items[idx] = updated
            saveSubsIndex(buildJsonObject {
                put("active", index.jText("active"))
                put("items", JsonArray(items))
            })
            updated
        }

        "service_status" -> buildJsonObject {
            put("installed", true)
            put("running", isVpnActive())
        }

        "elevation_status" -> buildJsonObject {
            put("elevated", true)
        }

        "ip_detect" -> detectIp(useProxy = args.jFlag("useProxy"))

        "ip_quality" -> fetchIpQuality(ip = args.jText("ip"), useProxy = args.jFlag("useProxy"))

        "read_logs" -> {
            val owner = args.jText("owner").ifBlank { "default" }
            val dnsOnly = args.jFlag("dns")
            synchronized(logLock) {
                val baseIndex = totalLogCount - logBuffer.size
                val lastRead = logCursors[owner] ?: baseIndex
                val startOffset = (lastRead - baseIndex).coerceIn(0L, logBuffer.size.toLong()).toInt()
                logCursors[owner] = totalLogCount
                val list = logBuffer.drop(startOffset).let { entries ->
                    if (!dnsOnly) entries
                    else entries.filter { it.jText("message").contains("dns", ignoreCase = true) }
                }
                JsonArray(list)
            }
        }

        "release_logs" -> {
            val owner = args.jText("owner").ifBlank { "default" }
            synchronized(logLock) {
                logCursors.remove(owner)
            }
            JsonPrimitive(true)
        }

        "export_logs" -> {
            val bin = runCatching { mihomoBinary() }.getOrNull()
            val dir = runCatching { mihomoDir() }.getOrNull()
            val header = listOf(
                "[diag] abis=${android.os.Build.SUPPORTED_ABIS.joinToString(",")}",
                "[diag] coreAlive=${isCoreAlive()} vpnActive=${isVpnActive()} bgAlive=${isBgProcessAlive()} startupError=$startupError",
                "[diag] bin=${bin?.absolutePath} exists=${bin?.exists()} len=${bin?.length()}",
                "[diag] geoip.metadb=${dir?.let { File(it, "geoip.metadb").length() }} GeoSite.dat=${dir?.let { File(it, "GeoSite.dat").length() }}",
                "[diag] activeSub=${activeSubId()}",
            )
            val lines = synchronized(logLock) {
                logBuffer.map { "[${it.jText("level")}] ${it.jText("message")}" }
            }
            val allLines = header + lines
            val content = allLines.joinToString("\n") + "\n"
            val saved = activityBridge?.saveDocument("novaclash-logs.txt", content) == true
            buildJsonObject {
                put("saved", saved)
                put("lines", allLines.size)
            }
        }

        "save_text_file" -> {
            val defaultName = args.jText("defaultName").ifBlank { "novaclash.txt" }
            val content = args.jText("content")
            val saved = activityBridge?.saveDocument(defaultName, content) == true
            JsonPrimitive(saved)
        }

        "check_update" -> withContext(Dispatchers.IO) { checkUpdateInternal() }

        "download_update" -> startUpdateDownloadInternal(
            url = args.jText("url"),
            filename = args.jText("filename"),
            mirror = args.jText("mirror"),
        )

        "update_progress" -> updateProgressJson()

        "install_update" -> {
            val path = args.jText("path")
            require(path.isNotBlank() && File(path).exists()) { "未找到已下载的安装包" }
            val ok = activityBridge?.installApk(path) == true
            if (!ok) error("无法拉起系统安装界面，请检查安装未知应用权限")
            JsonPrimitive(true)
        }

        else -> JsonNull
    }

    private fun saveSubscriptionYaml(
        id: String,
        name: String,
        url: String,
        rawBody: String,
        userInfoHeader: String?,
        existing: JsonObject?,
        pluginId: String? = null,
        pluginAccount: String? = null,
        trafficOverride: JsonObject? = null,
    ): JsonObject {
        val parsed = previewProfileInternal(id, name, url, rawBody)
        val decodedBody = unwrapBase64IfNeeded(rawBody).trim().removePrefix("\uFEFF")
        writeTextAtomic(subYamlFile(id), decodedBody)

        val userInfo = parseSubscriptionUserInfo(userInfoHeader)
        val resolvedPluginId = pluginId ?: existing?.jText("pluginId")?.ifBlank { null }
        val resolvedPluginAccount = pluginAccount ?: existing?.jText("pluginAccount")?.ifBlank { null }
        val item = buildJsonObject {
            put("id", id)
            put("name", name)
            put("url", url)
            put("proxies", parsed.jInt("proxies", 0))
            put("groups", parsed.jInt("groups", 0))
            put("rules", parsed.jInt("rules", 0))
            put("updatedAt", System.currentTimeMillis() / 1000L)
            put("upload", trafficOverride?.jLong("upload") ?: userInfo["upload"] ?: existing?.jLong("upload") ?: 0L)
            put("download", trafficOverride?.jLong("download") ?: userInfo["download"] ?: existing?.jLong("download") ?: 0L)
            put("total", trafficOverride?.jLong("total") ?: userInfo["total"] ?: existing?.jLong("total") ?: 0L)
            put("expire", trafficOverride?.jLong("expire") ?: userInfo["expire"] ?: existing?.jLong("expire") ?: 0L)
            if (resolvedPluginId != null) put("pluginId", resolvedPluginId)
            if (resolvedPluginAccount != null) put("pluginAccount", resolvedPluginAccount)
        }

        val index = loadSubsIndex()
        val items = index["items"].jArr().filterIsInstance<JsonObject>().toMutableList()
        val existingIdx = items.indexOfFirst { it.jText("id") == id }
        val nextActive: String
        if (existingIdx >= 0) {
            items[existingIdx] = item
            nextActive = index.jText("active").ifBlank { id }
        } else {
            items.add(item)
            nextActive = id
        }
        saveSubsIndex(buildJsonObject {
            put("active", nextActive)
            put("items", JsonArray(items))
        })
        return item
    }

    private fun parseSubscriptionUserInfo(header: String?): Map<String, Long> {
        if (header.isNullOrBlank()) return emptyMap()
        val out = mutableMapOf<String, Long>()
        for (part in header.split(';')) {
            val kv = part.trim().split('=', limit = 2)
            if (kv.size == 2) {
                val key = kv[0].trim().lowercase()
                val value = kv[1].trim().toDoubleOrNull()?.toLong() ?: continue
                out[key] = value
            }
        }
        return out
    }

    data class DownloadedSubscription(
        val body: String,
        val userInfo: String?,
        val title: String?,
    )

    private fun cleanSubTitle(raw: String?): String? {
        val clean = raw?.trim()?.filter { !it.isISOControl() }?.take(80).orEmpty()
        return if (clean.isBlank() || clean.contains("://")) null else clean
    }

    private fun parseProfileTitleHeader(header: String?): String? {
        val raw = header?.trim().orEmpty()
        if (raw.isEmpty()) return null
        val decoded = if (raw.startsWith("base64:", ignoreCase = true)) {
            runCatching {
                val b64 = raw.substringAfter(':').trim()
                val padded = b64.padEnd((b64.length + 3) / 4 * 4, '=')
                String(Base64.decode(padded, Base64.DEFAULT), StandardCharsets.UTF_8)
            }.getOrNull()
        } else {
            runCatching { URLDecoder.decode(raw, "UTF-8") }.getOrDefault(raw)
        }
        return cleanSubTitle(decoded)
    }

    private fun parseContentDispositionTitle(header: String?): String? {
        val raw = header?.trim().orEmpty()
        if (raw.isEmpty()) return null
        var candidate: String? = null
        for (part in raw.split(';')) {
            val p = part.trim()
            val lower = p.lowercase()
            if (lower.startsWith("filename*=")) {
                val valStr = p.substring("filename*=".length).trim().trim('"')
                val encoded = valStr.substringAfter("''", valStr)
                candidate = runCatching { URLDecoder.decode(encoded, "UTF-8") }.getOrDefault(encoded)
                break
            } else if (lower.startsWith("filename=") && candidate == null) {
                val valStr = p.substring("filename=".length).trim().trim('"')
                candidate = runCatching { URLDecoder.decode(valStr, "UTF-8") }.getOrDefault(valStr)
            }
        }
        val stripped = candidate?.trim()
            ?.removeSuffix(".yaml")
            ?.removeSuffix(".yml")
            ?.removeSuffix(".txt")
        return cleanSubTitle(stripped)
    }

    suspend fun downloadSubscriptionWithHeaders(urlStr: String): DownloadedSubscription = withContext(Dispatchers.IO) {
        val customUa = loadSettings().jText("userAgent").trim()
        val ua = customUa.ifBlank { "clash.meta/NovaClash-$CURRENT_VERSION" }
        val conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            instanceFollowRedirects = true
            connectTimeout = 15_000
            readTimeout = 30_000
            setRequestProperty("User-Agent", ua)
            setRequestProperty("Accept", "*/*")
            setRequestProperty("Accept-Encoding", "gzip")
        }
        try {
            val code = conn.responseCode
            if (code !in 200..299) error("下载失败：HTTP $code")
            val encoding = conn.contentEncoding.orEmpty()
            val rawStream = if (encoding.equals("gzip", ignoreCase = true)) {
                java.util.zip.GZIPInputStream(conn.inputStream)
            } else {
                conn.inputStream
            }
            val bytes = rawStream.use { it.readBytes() }
            if (bytes.size > 12 * 1024 * 1024) error("配置文件过大")
            val body = bytes.toString(StandardCharsets.UTF_8)
            val userInfo = conn.getHeaderField("Subscription-Userinfo")
                ?: conn.getHeaderField("subscription-userinfo")
            val title = parseProfileTitleHeader(
                conn.getHeaderField("Profile-Title") ?: conn.getHeaderField("profile-title")
            ) ?: parseContentDispositionTitle(
                conn.getHeaderField("Content-Disposition") ?: conn.getHeaderField("content-disposition")
            )
            DownloadedSubscription(body = body, userInfo = userInfo, title = title)
        } finally {
            conn.disconnect()
        }
    }

    suspend fun downloadWithHeaders(urlStr: String): Pair<String, String?> {
        val d = downloadSubscriptionWithHeaders(urlStr)
        return d.body to d.userInfo
    }

    private fun proxyForIpRequest(useProxy: Boolean): Proxy {
        if (!useProxy) return Proxy.NO_PROXY
        val port = loadSettings().jInt("mixedPort", DEFAULT_MIXED_PORT)
        return Proxy(Proxy.Type.HTTP, InetSocketAddress("127.0.0.1", port))
    }

    private suspend fun httpGetJson(urlStr: String, useProxy: Boolean, timeoutMs: Int = 6000): JsonObject? =
        withContext(Dispatchers.IO) {
            runCatching {
                val conn = (URL(urlStr).openConnection(proxyForIpRequest(useProxy)) as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = timeoutMs
                    readTimeout = timeoutMs
                    setRequestProperty("User-Agent", "NovaClash/0.1.0")
                    setRequestProperty("Accept", "application/json")
                }
                try {
                    if (conn.responseCode !in 200..299) return@runCatching null
                    val text = conn.inputStream.bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
                    json.parseToJsonElement(text).jsonObject
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
        }

    private suspend fun detectIp(useProxy: Boolean): JsonObject {
        val primary = httpGetJson(
            "http://ip-api.com/json/?fields=status,countryCode,isp,org,query",
            useProxy = useProxy
        )
        if (primary != null && primary.jText("status") == "success") {
            val ip = primary.jText("query")
            if (ip.isNotBlank()) {
                return buildJsonObject {
                    put("ip", ip)
                    put("countryCode", primary.jText("countryCode").ifBlank { "UN" })
                    put("provider", primary.jText("isp").ifBlank { primary.jText("org") })
                }
            }
        }
        val fallback = httpGetJson("https://api.ip.sb/geoip", useProxy = useProxy)
        if (fallback != null && fallback.jText("ip").isNotBlank()) {
            return buildJsonObject {
                put("ip", fallback.jText("ip"))
                put("countryCode", fallback.jText("country_code").ifBlank { "UN" })
                put("provider", fallback.jText("isp").ifBlank { fallback.jText("organization") })
            }
        }
        return buildJsonObject {
            put("ip", "")
            put("countryCode", "UN")
            put("provider", "")
        }
    }

    private suspend fun fetchIpQuality(ip: String, useProxy: Boolean): JsonObject {
        if (ip.isBlank()) {
            return buildJsonObject {
                put("ipType", "住宅")
                put("purity", "普通")
                put("provider", "")
            }
        }
        val encodedIp = URLEncoder.encode(ip, "UTF-8")
        val res = httpGetJson(
            "http://ip-api.com/json/$encodedIp?fields=status,isp,org,hosting,proxy,mobile",
            useProxy = useProxy
        )
        if (res == null || res.jText("status") != "success") {
            return buildJsonObject {
                put("ipType", "住宅")
                put("purity", "普通")
                put("provider", "")
            }
        }
        val hosting = res.jFlag("hosting")
        val proxy = res.jFlag("proxy")
        val mobile = res.jFlag("mobile")
        val ipType = when {
            hosting || proxy -> "机房"
            mobile -> "移动"
            else -> "住宅"
        }
        val purity = when {
            !hosting && !proxy -> "极佳"
            hosting && !proxy -> "良好"
            else -> "普通"
        }
        val provider = res.jText("isp").ifBlank { res.jText("org") }
        return buildJsonObject {
            put("ipType", ipType)
            put("purity", purity)
            put("provider", provider)
        }
    }

    fun parseSubscriptionLink(input: String): JsonObject {
        var value = input.trim()
        var name = ""
        require(value.isNotEmpty() && value.length <= 8192 && !value.any { it == '\r' || it == '\n' || it == '\u0000' || it == '\\' }) {
            "请输入有效的 HTTP(S) 订阅或 Clash 分享链接"
        }
        val uri = runCatching { URI(value) }.getOrNull()
            ?: throw IllegalArgumentException("请输入有效的 HTTP(S) 订阅或 Clash 分享链接")
        val scheme = uri.scheme?.lowercase().orEmpty()
        if (scheme in setOf("clash", "clash-verge", "flclash")) {
            val host = uri.host?.lowercase().orEmpty()
            require(host in setOf("install-config", "import", "")) {
                "请输入有效的 HTTP(S) 订阅或 Clash 分享链接"
            }
            val queryParams = parseQueryParams(uri.rawQuery.orEmpty())
            val urls = queryParams["url"].orEmpty()
            require(urls.size == 1) { "请输入有效的 HTTP(S) 订阅或 Clash 分享链接" }
            value = urls.first().trim()
            name = queryParams["name"]?.firstOrNull()?.trim()?.take(80).orEmpty()
        }
        require(value.startsWith("http://", ignoreCase = true) || value.startsWith("https://", ignoreCase = true)) {
            "请输入有效的 HTTP(S) 订阅或 Clash 分享链接"
        }
        val target = runCatching { URI(value) }.getOrNull()
            ?: throw IllegalArgumentException("请输入有效的 HTTP(S) 订阅或 Clash 分享链接")
        val targetHost = target.host.orEmpty()
        require(targetHost.isNotBlank() && target.userInfo.isNullOrEmpty()) {
            "请输入有效的 HTTP(S) 订阅或 Clash 分享链接"
        }
        return buildJsonObject {
            put("url", target.toString())
            put("name", name.ifBlank { targetHost })
        }
    }

    private fun parseQueryParams(rawQuery: String): Map<String, List<String>> {
        if (rawQuery.isBlank()) return emptyMap()
        val result = mutableMapOf<String, MutableList<String>>()
        for (pair in rawQuery.split('&')) {
            if (pair.isBlank()) continue
            val idx = pair.indexOf('=')
            val key = if (idx >= 0) URLDecoder.decode(pair.substring(0, idx), "UTF-8") else URLDecoder.decode(pair, "UTF-8")
            val value = if (idx >= 0) URLDecoder.decode(pair.substring(idx + 1), "UTF-8") else ""
            result.getOrPut(key) { mutableListOf() }.add(value)
        }
        return result
    }

    private fun unwrapBase64IfNeeded(source: String): String {
        val compact = source.filterNot { it.isWhitespace() }.replace('-', '+').replace('_', '/')
        if (compact.length < 16 || compact.contains(':')) return source
        return runCatching {
            val padded = compact.padEnd((compact.length + 3) / 4 * 4, '=')
            val bytes = Base64.decode(padded, Base64.DEFAULT)
            val text = String(bytes, StandardCharsets.UTF_8)
            if (text.any { it == '\uFFFD' }) source else text
        }.getOrDefault(source)
    }

    fun previewProfileInternal(id: String, name: String, url: String, body: String): JsonObject {
        val source = unwrapBase64IfNeeded(body).trim().removePrefix("\uFEFF")
        val nodes = linkedMapOf<String, JsonElement>()
        val lines = source.lines().map { it.trim() }.filter { it.isNotBlank() && !it.startsWith("#") }
        val linkRegex = Regex("(?i)^(ss|ssr|trojan|vmess|vless|hysteria2?|hy2|tuic|anytls|wireguard)://.+")

        val doc: Map<String, Any?> = if (lines.isNotEmpty() && lines.all(linkRegex::matches)) {
            lines.forEachIndexed { index, line ->
                val type = line.substringBefore(':')
                val rawLabel = line.substringAfter('#', "")
                val decodedLabel = runCatching { URLDecoder.decode(rawLabel, "UTF-8") }.getOrDefault("")
                val label = decodedLabel.ifBlank { "$type ${index + 1}" }
                val unique = if (label in nodes) "$label #$index" else label
                nodes[unique] = buildJsonObject { put("type", type) }
            }
            emptyMap()
        } else {
            runCatching { parseYamlToMutableMap(source) }
                .getOrElse {
                    val reason = it.message?.lineSequence()?.firstOrNull()?.take(120).orEmpty()
                    error(if (reason.isNotBlank()) "无法解析配置：$reason" else "无法解析配置，请检查 YAML 或 Base64 内容")
                }
        }

        val proxiesList = doc["proxies"] as? List<*> ?: emptyList<Any>()
        for (item in proxiesList) {
            val map = item as? Map<*, *> ?: continue
            val label = map["name"]?.toString().orEmpty()
            val type = map["type"]?.toString().orEmpty()
            require(label.isNotBlank() && type.isNotBlank()) { "节点缺少名称或协议" }
            nodes[label] = buildJsonObject { put("type", type) }
        }

        val count = nodes.size
        fun addGroup(label: String, type: String, choices: List<String>) {
            val arr = JsonArray(choices.map { JsonPrimitive(it) })
            nodes[label] = buildJsonObject {
                put("type", type)
                put("all", arr)
                put("now", arr.firstOrNull() ?: JsonNull)
            }
        }

        val groupsList = doc["proxy-groups"] as? List<*> ?: emptyList<Any>()
        for (item in groupsList) {
            val map = item as? Map<*, *> ?: continue
            val gName = map["name"]?.toString().orEmpty()
            if (gName.isBlank()) continue
            val rawType = map["type"]?.toString().orEmpty()
            val gType = if (rawType == "select") "Selector" else rawType
            val choices = (map["proxies"] as? List<*>)?.mapNotNull { it?.toString() }.orEmpty()
            addGroup(gName, gType, choices)
        }

        if (count > 0 && nodes.size == count) {
            addGroup("GLOBAL", "Selector", nodes.keys.toList())
        }

        val rulesList = (doc["rules"] as? List<*>)?.mapNotNull { it?.toString() }.orEmpty()
        val ruleObjs = rulesList.map { line ->
            val parts = line.split(',').map { it.trim() }.dropLastWhile { it == "no-resolve" }
            buildJsonObject {
                put("kind", parts.firstOrNull().orEmpty())
                put("value", parts.drop(1).dropLast(1).joinToString(","))
                put("policy", parts.lastOrNull().orEmpty())
            }
        }

        val hasProxyProviders = (doc["proxy-providers"] as? Map<*, *>)?.isNotEmpty() == true
        require(nodes.isNotEmpty() || ruleObjs.isNotEmpty() || hasProxyProviders) { "未找到节点、策略组或规则" }

        return buildJsonObject {
            put("id", id)
            put("name", name)
            put("url", url)
            put("proxies", count)
            put("groups", nodes.size - count)
            put("rules", ruleObjs.size)
            put("nodes", JsonObject(nodes))
            put("entries", JsonArray(ruleObjs))
        }
    }

    private data class UpdateProgressState(
        val status: String = "idle",
        val downloaded: Long = 0L,
        val total: Long = 0L,
        val speedBps: Long = 0L,
        val path: String = "",
        val error: String = "",
    )

    private val updateLock = Any()
    private var updateProgressState = UpdateProgressState()

    private fun updateProgressJson(): JsonObject = synchronized(updateLock) {
        buildJsonObject {
            put("status", updateProgressState.status)
            put("downloaded", updateProgressState.downloaded)
            put("total", updateProgressState.total)
            put("speedBps", updateProgressState.speedBps)
            put("path", updateProgressState.path)
            put("error", updateProgressState.error)
        }
    }

    private fun parseVersionTuple(raw: String): List<Long> {
        val cleaned = raw.trim().trimStart('v', 'V')
        val idx = cleaned.indexOf('-')
        val core = if (idx >= 0) cleaned.substring(0, idx) else cleaned
        val pre = if (idx >= 0) cleaned.substring(idx + 1) else null
        val parts = core.split('.').map { it.toLongOrNull() ?: 0L }
        val major = parts.getOrElse(0) { 0L }
        val minor = parts.getOrElse(1) { 0L }
        val patch = parts.getOrElse(2) { 0L }
        val isStable = if (pre == null) 1L else 0L
        val preNum = if (pre == null) Long.MAX_VALUE else {
            pre.dropWhile { !it.isDigit() }.takeWhile { it.isDigit() }.toLongOrNull() ?: 0L
        }
        return listOf(major, minor, patch, isStable, preNum)
    }

    private fun isNewerVersion(current: String, latest: String): Boolean {
        val a = parseVersionTuple(current)
        val b = parseVersionTuple(latest)
        for (i in a.indices) {
            if (b[i] != a[i]) return b[i] > a[i]
        }
        return false
    }

    private fun applyUpdateMirror(url: String, mirror: String): String {
        val m = mirror.trim()
        if (m.isEmpty() || m == "direct" || m == "直连 GitHub") return url
        if (m == "gh-proxy.com") return "https://gh-proxy.com/$url"
        if (m == "ghfast.top") return "https://ghfast.top/$url"
        val prefix = if (m.startsWith("http://") || m.startsWith("https://")) {
            m.trimEnd('/')
        } else {
            "https://${m.trimEnd('/')}"
        }
        return "$prefix/$url"
    }

    private fun checkUpdateInternal(): JsonObject {
        val mixedPort = loadSettings().jInt("mixedPort", DEFAULT_MIXED_PORT)
        val attempts = if (isCoreAlive() && mixedPort > 0) listOf<Int?>(null, mixedPort) else listOf<Int?>(null)
        var lastErr = "检查更新失败，请检查网络连接"
        var body: String? = null
        for (proxyPort in attempts) {
            try {
                val conn = openHttpConnection(REPO_RELEASES_API, proxyPort, 12000, 12000)
                conn.setRequestProperty("Accept", "application/vnd.github+json")
                conn.setRequestProperty("User-Agent", "NovaClash/$CURRENT_VERSION")
                val code = conn.responseCode
                if (code in 200..299) {
                    body = conn.inputStream.bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
                    conn.disconnect()
                    break
                } else {
                    lastErr = "GitHub 接口返回 HTTP $code"
                    conn.disconnect()
                }
            } catch (e: Exception) {
                lastErr = "连接 GitHub 失败：${e.message ?: e::class.java.simpleName}"
            }
        }
        val raw = body ?: error(lastErr)
        val list = json.parseToJsonElement(raw).jArr().filterIsInstance<JsonObject>()
        val latest = list.firstOrNull { !it.jFlag("draft") } ?: error("仓库暂无可用发布版本")
        val assets = latest["assets"].jArr().filterIsInstance<JsonObject>()
        val asset = assets.firstOrNull { it.jText("name").lowercase().endsWith(".apk") }
        val latestVer = latest.jText("tag_name").trimStart('v', 'V')
        return buildJsonObject {
            put("currentVersion", CURRENT_VERSION)
            put("latestVersion", latestVer)
            put("hasUpdate", isNewerVersion(CURRENT_VERSION, latestVer))
            put("prerelease", latest.jFlag("prerelease"))
            put("notes", latest.jText("body"))
            put("publishedAt", latest.jText("published_at"))
            put("assetName", asset?.jText("name").orEmpty())
            put("assetSize", asset?.jLong("size") ?: 0L)
            put("downloadUrl", asset?.jText("browser_download_url").orEmpty())
            put("releaseUrl", latest.jText("html_url"))
        }
    }

    private fun openHttpConnection(
        urlStr: String,
        proxyPort: Int?,
        connectTimeoutMs: Int,
        readTimeoutMs: Int,
    ): HttpURLConnection {
        val url = URL(urlStr)
        val conn = if (proxyPort != null && proxyPort > 0) {
            val proxy = Proxy(Proxy.Type.HTTP, InetSocketAddress("127.0.0.1", proxyPort))
            url.openConnection(proxy) as HttpURLConnection
        } else {
            url.openConnection() as HttpURLConnection
        }
        conn.connectTimeout = connectTimeoutMs
        conn.readTimeout = readTimeoutMs
        conn.instanceFollowRedirects = true
        return conn
    }

    private fun startUpdateDownloadInternal(url: String, filename: String, mirror: String): JsonObject {
        val cleanUrl = url.trim()
        require(cleanUrl.startsWith("https://github.com/SmailPang/NovaClash/")) {
            "仅允许下载 NovaClash 官方 GitHub 发布包"
        }
        val safeName = filename.filter { it.isLetterOrDigit() || it == '.' || it == '-' || it == '_' }
        require(safeName.isNotEmpty()) { "文件名无效" }

        val ctx = requireNotNull(appContext) { "Android context not initialized" }
        val destDir = File(ctx.cacheDir, "updates").apply { mkdirs() }
        val destFile = File(destDir, safeName)
        val tmpFile = File(destDir, "$safeName.part")

        synchronized(updateLock) {
            updateProgressState = UpdateProgressState(
                status = "downloading",
                downloaded = 0L,
                total = 0L,
                speedBps = 0L,
                path = destFile.absolutePath,
                error = "",
            )
        }

        val targetUrl = applyUpdateMirror(cleanUrl, mirror)
        val useDirectOnly = mirror.trim().isNotEmpty() && mirror.trim() != "direct" && mirror.trim() != "直连 GitHub"
        val mixedPort = loadSettings().jInt("mixedPort", DEFAULT_MIXED_PORT)
        val proxyPort = if (!useDirectOnly && isCoreAlive() && mixedPort > 0) mixedPort else null

        backendScope.launch {
            try {
                val conn = openHttpConnection(targetUrl, proxyPort, 15000, 30000)
                conn.setRequestProperty("User-Agent", "NovaClash/$CURRENT_VERSION")
                val code = conn.responseCode
                if (code !in 200..299) {
                    conn.disconnect()
                    error("下载失败：HTTP $code")
                }
                val total = conn.contentLengthLong.coerceAtLeast(0L)
                synchronized(updateLock) {
                    updateProgressState = updateProgressState.copy(total = total)
                }
                val started = System.currentTimeMillis()
                var downloaded = 0L
                val buf = ByteArray(32 * 1024)
                conn.inputStream.use { input ->
                    tmpFile.outputStream().use { out ->
                        while (true) {
                            val n = input.read(buf)
                            if (n <= 0) break
                            out.write(buf, 0, n)
                            downloaded += n
                            val elapsedSec = ((System.currentTimeMillis() - started) / 1000.0).coerceAtLeast(0.1)
                            val speed = (downloaded / elapsedSec).toLong()
                            synchronized(updateLock) {
                                updateProgressState = updateProgressState.copy(
                                    downloaded = downloaded,
                                    speedBps = speed,
                                )
                            }
                        }
                        out.flush()
                    }
                }
                conn.disconnect()
                if (destFile.exists()) destFile.delete()
                if (!tmpFile.renameTo(destFile)) {
                    tmpFile.copyTo(destFile, overwrite = true)
                    tmpFile.delete()
                }
                synchronized(updateLock) {
                    updateProgressState = updateProgressState.copy(
                        status = "ready",
                        downloaded = downloaded,
                        total = if (total > 0L) total else downloaded,
                        speedBps = 0L,
                    )
                }
            } catch (e: Exception) {
                tmpFile.delete()
                synchronized(updateLock) {
                    updateProgressState = updateProgressState.copy(
                        status = "error",
                        speedBps = 0L,
                        error = e.message ?: "下载失败",
                    )
                }
            }
        }
        return updateProgressJson()
    }

    private fun JsonElement?.jStr(): String = (this as? JsonPrimitive)?.contentOrNull.orEmpty()
    private fun JsonElement?.jArr(): JsonArray = this as? JsonArray ?: JsonArray(emptyList())
    private fun JsonObject.jText(key: String): String = get(key).jStr()
    private fun JsonObject.jFlag(key: String): Boolean = jText(key).equals("true", ignoreCase = true)
    private fun JsonObject.jInt(key: String, default: Int): Int =
        (get(key) as? JsonPrimitive)?.intOrNull ?: default
    private fun JsonObject.jLong(key: String): Long? =
        (get(key) as? JsonPrimitive)?.longOrNull
}
