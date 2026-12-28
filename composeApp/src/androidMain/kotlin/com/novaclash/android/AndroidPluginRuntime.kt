package com.novaclash.android

import android.content.Context
import android.util.Base64
import kotlinx.coroutines.Dispatchers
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
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.mozilla.javascript.Context as RhinoContext
import org.mozilla.javascript.ScriptableObject
import org.yaml.snakeyaml.DumperOptions
import org.yaml.snakeyaml.LoaderOptions
import org.yaml.snakeyaml.Yaml
import org.yaml.snakeyaml.constructor.SafeConstructor
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URI
import java.net.URL
import java.net.URLEncoder
import java.nio.charset.StandardCharsets
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.UUID
import java.util.zip.Inflater
import java.util.zip.ZipInputStream
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

object AndroidPluginRuntime {
    private const val MAX_PLUGIN_BYTES = 32 * 1024 * 1024
    private const val MAX_SCRIPT_BYTES = 4 * 1024 * 1024
    private const val MAX_HTTP_BODY_BYTES = 12 * 1024 * 1024
    private const val DEVICE_PREFS = "novaclash_plugin_device"
    private val json = Json { ignoreUnknownKeys = true; isLenient = true; encodeDefaults = true }
    private val storeLock = Any()

    private fun ctx(): Context = AndroidBackend.appContext ?: error("Android Context 未初始化")
    private fun rootDir(): File = File(ctx().filesDir, "plugins").apply { mkdirs() }
    private fun indexFile(): File = File(rootDir(), "index.json")
    private fun pkgDir(id: String): File = File(rootDir(), "pkg_$id")
    private fun yamlFile(id: String): File = File(rootDir(), "yaml_$id.yaml")

    private fun loadIndex(): MutableList<JsonObject> = synchronized(storeLock) {
        val f = indexFile()
        if (!f.exists()) return mutableListOf()
        runCatching {
            json.parseToJsonElement(f.readText(StandardCharsets.UTF_8))
                .jsonArray
                .filterIsInstance<JsonObject>()
                .toMutableList()
        }.getOrElse { mutableListOf() }
    }

    private fun saveIndex(items: List<JsonObject>) = synchronized(storeLock) {
        val tmp = File(rootDir(), "index_${UUID.randomUUID()}.tmp")
        tmp.writeText(JsonArray(items).toString(), StandardCharsets.UTF_8)
        val dest = indexFile()
        if (dest.exists()) dest.delete()
        tmp.renameTo(dest)
    }

    fun listPlugins(): JsonArray = JsonArray(loadIndex())

    fun findPlugin(id: String): JsonObject? = loadIndex().firstOrNull { it.jText("id") == id }

    fun importPlugin(filename: String, contentBase64: String): JsonObject {
        val rawBytes = Base64.decode(contentBase64.trim(), Base64.DEFAULT)
        require(rawBytes.isNotEmpty()) { "插件文件内容为空" }
        require(rawBytes.size <= MAX_PLUGIN_BYTES) { "插件文件超过 32 MB 限制" }

        val isZip = filename.endsWith(".zip", ignoreCase = true) ||
            (rawBytes.size >= 2 && rawBytes[0] == 0x50.toByte() && rawBytes[1] == 0x4B.toByte())

        return if (isZip) {
            importZipPlugin(filename, rawBytes)
        } else {
            importYamlPlugin(filename, rawBytes)
        }
    }

    private fun importZipPlugin(filename: String, rawBytes: ByteArray): JsonObject {
        val entries = linkedMapOf<String, ByteArray>()
        ZipInputStream(ByteArrayInputStream(rawBytes)).use { zis ->
            var entry = zis.nextEntry
            while (entry != null) {
                val entryName = entry.name.replace('\\', '/').trimStart('/')
                if (!entry.isDirectory && entryName.isNotBlank() && !entryName.contains("..")) {
                    val buf = ByteArrayOutputStream()
                    val chunk = ByteArray(8192)
                    var n: Int
                    while (zis.read(chunk).also { n = it } >= 0) {
                        buf.write(chunk, 0, n)
                    }
                    entries[entryName] = buf.toByteArray()
                }
                zis.closeEntry()
                entry = zis.nextEntry
            }
        }

        val manifestKey = entries.keys.firstOrNull { it == "plugin.json" || it.endsWith("/plugin.json") }
            ?: error("插件包缺少 plugin.json 清单文件")
        val prefix = manifestKey.removeSuffix("plugin.json")
        val manifestText = String(entries[manifestKey]!!, StandardCharsets.UTF_8)
        val manifest = runCatching { json.parseToJsonElement(manifestText).jsonObject }
            .getOrElse { error("plugin.json 格式无效：${it.message}") }

        val manifestId = manifest.jText("id").trim()
        val name = manifest.jText("name").trim()
        val apiVersion = manifest["apiVersion"]?.jsonPrimitive?.intOrNull ?: 0
        val entryScript = manifest.jText("entry").trim().ifBlank { "main.js" }
        require(manifestId.isNotBlank()) { "plugin.json 缺少 id" }
        require(name.isNotBlank()) { "plugin.json 缺少 name" }
        require(apiVersion == 1) { "不支持的插件 API 版本：$apiVersion" }

        val scriptKey = prefix + entryScript.trimStart('/')
        val scriptBytes = entries[scriptKey] ?: error("插件包缺少入口脚本：$entryScript")
        require(scriptBytes.size <= MAX_SCRIPT_BYTES) { "插件脚本超过 4 MB 限制" }

        val items = loadIndex()
        val existingIdx = items.indexOfFirst { it.jText("manifestId") == manifestId }
        val pluginId = if (existingIdx >= 0) items[existingIdx].jText("id") else UUID.randomUUID().toString()
        val wasEnabled = if (existingIdx >= 0) items[existingIdx].jFlag("enabled") else true

        val destDir = pkgDir(pluginId)
        if (destDir.exists()) destDir.deleteRecursively()
        destDir.mkdirs()
        for ((k, v) in entries) {
            val rel = if (prefix.isNotEmpty() && k.startsWith(prefix)) k.removePrefix(prefix) else k
            if (rel.isBlank() || rel.contains("..")) continue
            val outFile = File(destDir, rel)
            outFile.parentFile?.mkdirs()
            outFile.writeBytes(v)
        }

        val item = buildJsonObject {
            put("id", pluginId)
            put("name", name)
            put("filename", filename)
            put("kind", "js-plugin")
            put("enabled", wasEnabled)
            put("size", rawBytes.size.toLong())
            put("updatedAt", System.currentTimeMillis() / 1000L)
            put("description", manifest.jText("description"))
            put("manifestId", manifestId)
            put("version", manifest.jText("version").ifBlank { "1.0.0" })
            put("author", manifest.jText("author"))
            put("entry", entryScript)
            put("permissions", manifest["permissions"] ?: JsonArray(emptyList()))
            put("allowedHosts", manifest["allowedHosts"] ?: JsonArray(emptyList()))
            put("hooks", manifest["hooks"] ?: JsonArray(emptyList()))
            manifest["profileSource"]?.let { put("profileSource", it) }
        }

        if (existingIdx >= 0) items[existingIdx] = item else items.add(item)
        saveIndex(items)
        return item
    }

    private fun importYamlPlugin(filename: String, rawBytes: ByteArray): JsonObject {
        val text = String(rawBytes, StandardCharsets.UTF_8)
        runCatching { AndroidBackend.parseYamlToMutableMap(text) }
            .getOrElse { error("YAML 插件解析失败：${it.message}") }
        val items = loadIndex()
        val pluginId = UUID.randomUUID().toString()
        yamlFile(pluginId).writeText(text, StandardCharsets.UTF_8)
        val displayName = filename.removeSuffix(".yaml").removeSuffix(".yml").ifBlank { "YAML 插件" }
        val item = buildJsonObject {
            put("id", pluginId)
            put("name", displayName)
            put("filename", filename)
            put("kind", "yaml-merge")
            put("enabled", true)
            put("size", rawBytes.size.toLong())
            put("updatedAt", System.currentTimeMillis() / 1000L)
            put("description", "YAML 配置合并插件")
            put("manifestId", "")
            put("version", "1.0.0")
            put("author", "")
            put("entry", "")
            put("permissions", JsonArray(emptyList()))
            put("allowedHosts", JsonArray(emptyList()))
            put("hooks", JsonArray(emptyList()))
        }
        items.add(item)
        saveIndex(items)
        return item
    }

    fun togglePlugin(id: String, enabled: Boolean): JsonObject {
        val items = loadIndex()
        val idx = items.indexOfFirst { it.jText("id") == id }
        require(idx >= 0) { "插件不存在" }
        val updated = JsonObject(items[idx] + ("enabled" to JsonPrimitive(enabled)))
        items[idx] = updated
        saveIndex(items)
        return updated
    }

    fun removePlugin(id: String): Boolean {
        val items = loadIndex()
        val removed = items.removeAll { it.jText("id") == id }
        if (removed) {
            saveIndex(items)
            runCatching { pkgDir(id).deleteRecursively() }
            runCatching { yamlFile(id).delete() }
            runCatching {
                ctx().getSharedPreferences("novaclash_plugin_secret_$id", Context.MODE_PRIVATE)
                    .edit().clear().apply()
            }
        }
        return removed
    }

    suspend fun executeHook(
        plugin: JsonObject,
        hookName: String,
        arg: JsonElement,
        mixedPort: Int,
    ): JsonObject = withContext(Dispatchers.IO) {
        val pluginId = plugin.jText("id")
        val manifestId = plugin.jText("manifestId")
        val entry = plugin.jText("entry").ifBlank { "main.js" }
        val scriptFile = File(pkgDir(pluginId), entry)
        require(scriptFile.exists()) { "插件脚本不存在：$entry" }
        val script = scriptFile.readText(StandardCharsets.UTF_8)

        val permissions = (plugin["permissions"] as? JsonArray)
            ?.mapNotNull { it.jsonPrimitive.contentOrNull } ?: emptyList()
        val allowedHosts = (plugin["allowedHosts"] as? JsonArray)
            ?.mapNotNull { it.jsonPrimitive.contentOrNull } ?: emptyList()

        val meta = buildJsonObject {
            put("pluginId", pluginId)
            put("manifestId", manifestId)
            put("version", plugin.jText("version"))
            put("mixedPort", mixedPort)
        }

        val bridge = NovaHostBridge(
            context = ctx(),
            pluginId = pluginId,
            manifestId = manifestId,
            permissions = permissions,
            allowedHosts = allowedHosts,
            mixedPort = mixedPort,
        )

        val rhino = RhinoContext.enter()
        try {
            rhino.isInterpretedMode = true
            rhino.languageVersion = RhinoContext.VERSION_ES6
            val scope = rhino.initStandardObjects()
            ScriptableObject.putProperty(scope, "__novaHost", RhinoContext.javaToJS(bridge, scope))
            rhino.evaluateString(scope, NOVA_SHIM_JS, "nova-sdk-shim.js", 1, null)
            rhino.evaluateString(scope, rewriteConstForRhino(script), entry, 1, null)

            ScriptableObject.putProperty(scope, "__hookArgJson", arg.toString())
            ScriptableObject.putProperty(scope, "__hookMetaJson", meta.toString())
            val invokeJs = """
                (function() {
                    if (typeof $hookName !== "function") {
                        throw new Error("插件未定义函数：$hookName");
                    }
                    var argObj = JSON.parse(__hookArgJson);
                    var metaObj = JSON.parse(__hookMetaJson);
                    var res = $hookName(argObj, metaObj);
                    return JSON.stringify(res === undefined ? null : res);
                })();
            """.trimIndent()
            val rawOut = rhino.evaluateString(scope, invokeJs, "invoke-$hookName.js", 1, null)
            val jsonStr = RhinoContext.toString(rawOut)
            val parsed = runCatching { json.parseToJsonElement(jsonStr) }.getOrNull()
            parsed as? JsonObject ?: error("插件返回格式无效")
        } catch (e: org.mozilla.javascript.JavaScriptException) {
            val msg = e.value?.toString()?.ifBlank { e.message } ?: "插件脚本执行失败"
            error(msg)
        } catch (e: org.mozilla.javascript.RhinoException) {
            error(e.details().ifBlank { e.message ?: "插件脚本执行异常" })
        } finally {
            RhinoContext.exit()
        }
    }

    class NovaHostBridge(
        private val context: Context,
        private val pluginId: String,
        private val manifestId: String,
        private val permissions: List<String>,
        private val allowedHosts: List<String>,
        private val mixedPort: Int,
    ) {
        private val prefs by lazy {
            context.getSharedPreferences("novaclash_plugin_secret_$pluginId", Context.MODE_PRIVATE)
        }
        private val random = SecureRandom()

        private fun requirePerm(perm: String) {
            require(perm in permissions) { "插件缺少权限：$perm" }
        }

        private fun hostAllowed(host: String): Boolean {
            if (allowedHosts.isEmpty()) return true
            val h = host.lowercase()
            return allowedHosts.any { pat ->
                val p = pat.trim().lowercase()
                if (p.isEmpty()) false
                else if (p.startsWith("*.")) {
                    val suffix = p.removePrefix("*.")
                    h == suffix || h.endsWith(".$suffix")
                } else h == p
            }
        }

        fun httpRequest(optsJson: String): String {
            requirePerm("network.http")
            val opts = json.parseToJsonElement(optsJson).jsonObject
            val urlStr = opts.jText("url")
            require(urlStr.isNotBlank()) { "缺少 url 参数" }
            val uri = URI(urlStr)
            require(uri.scheme.equals("http", true) || uri.scheme.equals("https", true)) {
                "仅支持 http 或 https 协议"
            }
            val host = uri.host.orEmpty()
            require(hostAllowed(host)) { "插件未被允许访问域名：$host" }

            val method = opts.jText("method").ifBlank { "GET" }.uppercase()
            val timeoutMs = (opts["timeoutMs"]?.jsonPrimitive?.intOrNull ?: 15000).coerceIn(1000, 45000)
            val followRedirect = opts["redirect"]?.jsonPrimitive?.contentOrNull?.equals("false", true) != true
            val proxyMode = opts.jText("proxy").ifBlank { "direct" }
            val bodyStr = opts["body"]?.jsonPrimitive?.contentOrNull
            val headersObj = opts["headers"] as? JsonObject

            val proxy = if (proxyMode == "core" && mixedPort > 0) {
                Proxy(Proxy.Type.HTTP, InetSocketAddress("127.0.0.1", mixedPort))
            } else {
                Proxy.NO_PROXY
            }

            val conn = (URL(urlStr).openConnection(proxy) as HttpURLConnection).apply {
                requestMethod = method
                instanceFollowRedirects = followRedirect
                connectTimeout = timeoutMs
                readTimeout = timeoutMs
                headersObj?.forEach { (k, v) ->
                    v.jsonPrimitive.contentOrNull?.let { setRequestProperty(k, it) }
                }
            }
            try {
                if (bodyStr != null && method in setOf("POST", "PUT", "PATCH", "DELETE")) {
                    conn.doOutput = true
                    conn.outputStream.use { it.write(bodyStr.toByteArray(StandardCharsets.UTF_8)) }
                }
                val status = conn.responseCode
                val stream = if (status in 200..399) conn.inputStream else (conn.errorStream ?: conn.inputStream)
                val bodyBytes = stream?.use { input ->
                    val out = ByteArrayOutputStream()
                    val buf = ByteArray(8192)
                    var n: Int
                    while (input.read(buf).also { n = it } >= 0) {
                        if (out.size() + n > MAX_HTTP_BODY_BYTES) error("响应体超过 12 MiB 上限")
                        out.write(buf, 0, n)
                    }
                    out.toByteArray()
                } ?: ByteArray(0)
                val respHeaders = buildJsonObject {
                    conn.headerFields.forEach { (k, vals) ->
                        if (k != null && !vals.isNullOrEmpty()) {
                            put(k.lowercase(), vals.joinToString(", "))
                        }
                    }
                }
                return buildJsonObject {
                    put("status", status)
                    put("headers", respHeaders)
                    put("body", String(bodyBytes, StandardCharsets.UTF_8))
                }.toString()
            } finally {
                conn.disconnect()
            }
        }

        fun dnsResolveTxt(domain: String): String {
            requirePerm("dns.txt")
            val encoded = URLEncoder.encode(domain.trim(), "UTF-8")
            val urls = listOf(
                "https://223.5.5.5/resolve?name=$encoded&type=TXT",
                "https://cloudflare-dns.com/dns-query?name=$encoded&type=TXT",
            )
            for (u in urls) {
                val res = runCatching {
                    val conn = (URL(u).openConnection(Proxy.NO_PROXY) as HttpURLConnection).apply {
                        requestMethod = "GET"
                        connectTimeout = 5000
                        readTimeout = 5000
                        setRequestProperty("Accept", "application/dns-json")
                    }
                    try {
                        val txt = conn.inputStream.bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
                        json.parseToJsonElement(txt).jsonObject
                    } finally {
                        conn.disconnect()
                    }
                }.getOrNull() ?: continue
                val answers = res["Answer"] as? JsonArray ?: continue
                val out = buildList {
                    for (ans in answers) {
                        val obj = ans as? JsonObject ?: continue
                        if (obj["type"]?.jsonPrimitive?.intOrNull == 16) {
                            val data = obj.jText("data").trim().trim('"').replace("\" \"", "")
                            if (data.isNotEmpty()) add(data)
                        }
                        if (size >= 16) break
                    }
                }
                if (out.isNotEmpty()) {
                    return buildJsonArray { out.forEach { add(JsonPrimitive(it)) } }.toString()
                }
            }
            return "[]"
        }

        fun sha256Hex(input: String): String {
            requirePerm("crypto")
            val digest = MessageDigest.getInstance("SHA-256").digest(input.toByteArray(StandardCharsets.UTF_8))
            return digest.joinToString("") { "%02x".format(it) }
        }

        fun sha256Base64(b64Input: String): String {
            requirePerm("crypto")
            val bytes = Base64.decode(b64Input.trim(), Base64.DEFAULT)
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            return Base64.encodeToString(digest, Base64.NO_WRAP)
        }

        fun hmacSha256(keyB64: String, dataB64: String): String {
            requirePerm("crypto")
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(SecretKeySpec(Base64.decode(keyB64.trim(), Base64.DEFAULT), "HmacSHA256"))
            val tag = mac.doFinal(Base64.decode(dataB64.trim(), Base64.DEFAULT))
            return Base64.encodeToString(tag, Base64.NO_WRAP)
        }

        fun hkdfSha256(ikmB64: String, saltB64: String?, info: String, outLen: Int): String {
            requirePerm("crypto")
            val len = outLen.coerceIn(1, 256)
            val ikm = Base64.decode(ikmB64.trim(), Base64.DEFAULT)
            val salt = if (!saltB64.isNullOrBlank()) Base64.decode(saltB64.trim(), Base64.DEFAULT) else ByteArray(32)
            val extractMac = Mac.getInstance("HmacSHA256")
            extractMac.init(SecretKeySpec(salt, "HmacSHA256"))
            val prk = extractMac.doFinal(ikm)

            val infoBytes = info.toByteArray(StandardCharsets.UTF_8)
            val out = ByteArrayOutputStream()
            var prev = ByteArray(0)
            var counter = 1
            while (out.size() < len) {
                val expandMac = Mac.getInstance("HmacSHA256")
                expandMac.init(SecretKeySpec(prk, "HmacSHA256"))
                expandMac.update(prev)
                expandMac.update(infoBytes)
                expandMac.update(counter.toByte())
                prev = expandMac.doFinal()
                out.write(prev)
                counter++
            }
            return Base64.encodeToString(out.toByteArray().copyOf(len), Base64.NO_WRAP)
        }

        fun aes256GcmDecrypt(keyB64: String, nonceB64: String, ctB64: String, tagB64: String, aad: String?): String {
            requirePerm("crypto")
            val key = Base64.decode(keyB64.trim(), Base64.DEFAULT)
            val nonce = Base64.decode(nonceB64.trim(), Base64.DEFAULT)
            val ct = Base64.decode(ctB64.trim(), Base64.DEFAULT)
            val tag = Base64.decode(tagB64.trim(), Base64.DEFAULT)
            require(key.size == 32) { "AES-256-GCM 密钥必须为 32 字节" }
            require(nonce.size == 12) { "AES-256-GCM nonce 必须为 12 字节" }
            require(tag.size == 16) { "AES-256-GCM tag 必须为 16 字节" }
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
            if (!aad.isNullOrEmpty()) cipher.updateAAD(aad.toByteArray(StandardCharsets.UTF_8))
            val combined = ByteArray(ct.size + tag.size)
            System.arraycopy(ct, 0, combined, 0, ct.size)
            System.arraycopy(tag, 0, combined, ct.size, tag.size)
            val plain = cipher.doFinal(combined)
            return Base64.encodeToString(plain, Base64.NO_WRAP)
        }

        fun aes256GcmEncrypt(keyB64: String, nonceB64: String, ptB64: String, aad: String?): String {
            requirePerm("crypto")
            val key = Base64.decode(keyB64.trim(), Base64.DEFAULT)
            val nonce = Base64.decode(nonceB64.trim(), Base64.DEFAULT)
            val pt = Base64.decode(ptB64.trim(), Base64.DEFAULT)
            require(key.size == 32) { "AES-256-GCM 密钥必须为 32 字节" }
            require(nonce.size == 12) { "AES-256-GCM nonce 必须为 12 字节" }
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
            if (!aad.isNullOrEmpty()) cipher.updateAAD(aad.toByteArray(StandardCharsets.UTF_8))
            val encrypted = cipher.doFinal(pt)
            val ct = encrypted.copyOf(encrypted.size - 16)
            val tag = encrypted.copyOfRange(encrypted.size - 16, encrypted.size)
            return buildJsonObject {
                put("ciphertext", Base64.encodeToString(ct, Base64.NO_WRAP))
                put("tag", Base64.encodeToString(tag, Base64.NO_WRAP))
            }.toString()
        }

        fun base64Encode(s: String): String {
            requirePerm("crypto")
            return Base64.encodeToString(s.toByteArray(StandardCharsets.UTF_8), Base64.NO_WRAP)
        }

        fun base64Decode(b64: String): String {
            requirePerm("crypto")
            return String(Base64.decode(b64.trim(), Base64.DEFAULT), StandardCharsets.UTF_8)
        }

        fun base64DecodeStrict(raw: String): String {
            requirePerm("crypto")
            val bytes = Base64.decode(raw, Base64.DEFAULT)
            val reencoded = Base64.encodeToString(bytes, Base64.NO_WRAP)
            require(reencoded == raw) { "Base64 非规范编码" }
            return reencoded
        }

        fun base64UrlEncode(b64Bytes: String): String {
            requirePerm("crypto")
            val bytes = Base64.decode(b64Bytes.trim(), Base64.DEFAULT)
            return Base64.encodeToString(bytes, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
        }

        fun base64UrlDecode(raw: String): String {
            requirePerm("crypto")
            val bytes = Base64.decode(raw.trim(), Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
            return Base64.encodeToString(bytes, Base64.NO_WRAP)
        }

        fun utf8ToBytes(s: String): String {
            requirePerm("crypto")
            return Base64.encodeToString(s.toByteArray(StandardCharsets.UTF_8), Base64.NO_WRAP)
        }

        fun bytesToUtf8(b64: String): String {
            requirePerm("crypto")
            return String(Base64.decode(b64.trim(), Base64.DEFAULT), StandardCharsets.UTF_8)
        }

        fun inflateRaw(b64: String, maxBytes: Int): String {
            requirePerm("crypto")
            val limit = maxBytes.coerceIn(1, 4 * 1024 * 1024)
            val input = Base64.decode(b64.trim(), Base64.DEFAULT)
            val inflater = Inflater(true)
            try {
                inflater.setInput(input)
                val out = ByteArrayOutputStream()
                val buf = ByteArray(4096)
                while (!inflater.finished()) {
                    val n = inflater.inflate(buf)
                    if (n == 0 && inflater.needsInput()) break
                    if (out.size() + n > limit) error("解压结果超出大小上限")
                    out.write(buf, 0, n)
                }
                return Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP)
            } finally {
                inflater.end()
            }
        }

        fun randomBytes(len: Int): String {
            requirePerm("crypto")
            val buf = ByteArray(len.coerceIn(1, 1024))
            random.nextBytes(buf)
            return Base64.encodeToString(buf, Base64.NO_WRAP)
        }

        fun yamlParse(yamlStr: String): String {
            val opts = LoaderOptions().apply { codePointLimit = 16 * 1024 * 1024; maxAliasesForCollections = 200 }
            val loaded = Yaml(SafeConstructor(opts)).load<Any?>(yamlStr)
            return anyToJsonElement(loaded).toString()
        }

        fun yamlStringify(jsonStr: String): String {
            val elem = json.parseToJsonElement(jsonStr)
            val opts = DumperOptions().apply {
                defaultFlowStyle = DumperOptions.FlowStyle.BLOCK
                isPrettyFlow = true
                width = 4096
            }
            return Yaml(opts).dump(jsonElementToAny(elem))
        }

        fun secretGet(key: String): String? {
            requirePerm("secret.store")
            return prefs.getString(key, null)
        }

        fun secretSet(key: String, value: String) {
            requirePerm("secret.store")
            prefs.edit().putString(key, value).apply()
        }

        fun secretDelete(key: String) {
            requirePerm("secret.store")
            prefs.edit().remove(key).apply()
        }

        fun deviceId(): String {
            val p = context.getSharedPreferences(DEVICE_PREFS, Context.MODE_PRIVATE)
            val seed = p.getString("device_seed", null)?.takeIf { it.isNotBlank() } ?: run {
                val created = UUID.randomUUID().toString()
                p.edit().putString("device_seed", created).apply()
                created
            }
            val md = MessageDigest.getInstance("SHA-256")
            md.update("NovaClash plugin device v1\n".toByteArray(StandardCharsets.UTF_8))
            md.update(seed.trim().toByteArray(StandardCharsets.UTF_8))
            md.update("\n".toByteArray(StandardCharsets.UTF_8))
            md.update(manifestId.toByteArray(StandardCharsets.UTF_8))
            return md.digest().joinToString("") { "%02x".format(it) }
        }

        fun log(msg: String) {
            AndroidBackend.appendLogLine("[plugin:$pluginId] $msg", "info")
        }
    }

    private fun anyToJsonElement(value: Any?): JsonElement = when (value) {
        null -> JsonNull
        is Boolean -> JsonPrimitive(value)
        is Number -> JsonPrimitive(value)
        is String -> JsonPrimitive(value)
        is Map<*, *> -> buildJsonObject {
            for ((k, v) in value) {
                if (k != null) put(k.toString(), anyToJsonElement(v))
            }
        }
        is Iterable<*> -> buildJsonArray {
            for (v in value) add(anyToJsonElement(v))
        }
        else -> JsonPrimitive(value.toString())
    }

    private fun jsonElementToAny(elem: JsonElement): Any? = when (elem) {
        is JsonNull -> null
        is JsonPrimitive -> when {
            elem.isString -> elem.content
            elem.content == "true" -> true
            elem.content == "false" -> false
            elem.content.toLongOrNull() != null -> elem.content.toLong()
            elem.content.toDoubleOrNull() != null -> elem.content.toDouble()
            else -> elem.content
        }
        is JsonArray -> elem.map { jsonElementToAny(it) }
        is JsonObject -> {
            val map = LinkedHashMap<String, Any?>()
            for ((k, v) in elem) map[k] = jsonElementToAny(v)
            map
        }
    }

    /**
     * Rhino 1.7/1.8 hoists `const` declarations to function scope as immutable slots,
     * causing `const x = arr[i]` inside loops to freeze on iteration 0.
     * Rewrites standalone `const` keywords (outside strings/comments/property names) to `var`.
     */
    private fun rewriteConstForRhino(src: String): String {
        val n = src.length
        val sb = StringBuilder(n)
        var i = 0
        fun isIdentStart(c: Char) = c == '_' || c == '$' || c.isLetter()
        fun isIdentPart(c: Char) = isIdentStart(c) || c.isDigit()
        while (i < n) {
            val c = src[i]
            when {
                c == '/' && i + 1 < n && src[i + 1] == '/' -> {
                    val start = i
                    i += 2
                    while (i < n && src[i] != '\n') i++
                    sb.append(src, start, i)
                }
                c == '/' && i + 1 < n && src[i + 1] == '*' -> {
                    val start = i
                    i += 2
                    while (i + 1 < n && !(src[i] == '*' && src[i + 1] == '/')) i++
                    i = (i + 2).coerceAtMost(n)
                    sb.append(src, start, i)
                }
                c == '\'' || c == '"' || c == '`' -> {
                    val quote = c
                    val start = i
                    i++
                    while (i < n) {
                        val ch = src[i]
                        if (ch == '\\') {
                            i = (i + 2).coerceAtMost(n)
                        } else if (ch == quote) {
                            i++
                            break
                        } else {
                            i++
                        }
                    }
                    sb.append(src, start, i)
                }
                isIdentStart(c) -> {
                    val start = i
                    i++
                    while (i < n && isIdentPart(src[i])) i++
                    val word = src.substring(start, i)
                    if (word == "const") {
                        var prev = start - 1
                        while (prev >= 0 && src[prev].isWhitespace()) prev--
                        var next = i
                        while (next < n && src[next].isWhitespace()) next++
                        val isPropAccess = prev >= 0 && src[prev] == '.'
                        val isPropKey = next < n && src[next] == ':'
                        if (!isPropAccess && !isPropKey) {
                            sb.append("var")
                        } else {
                            sb.append(word)
                        }
                    } else {
                        sb.append(word)
                    }
                }
                else -> {
                    sb.append(c)
                    i++
                }
            }
        }
        return sb.toString()
    }

    private fun JsonObject.jText(key: String): String =
        (get(key) as? JsonPrimitive)?.contentOrNull.orEmpty()

    private fun JsonObject.jFlag(key: String): Boolean =
        jText(key).equals("true", ignoreCase = true)

    private val NOVA_SHIM_JS = """
        var nova = Object.freeze({
            http: Object.freeze({
                request: function(opts) {
                    return JSON.parse(String(__novaHost.httpRequest(JSON.stringify(opts || {}))));
                }
            }),
            dns: Object.freeze({
                resolveTxt: function(domain) {
                    return JSON.parse(String(__novaHost.dnsResolveTxt(String(domain || ""))));
                }
            }),
            crypto: Object.freeze({
                sha256Hex: function(s) { return String(__novaHost.sha256Hex(String(s))); },
                sha256Base64: function(b64) { return String(__novaHost.sha256Base64(String(b64))); },
                hmacSha256: function(k, d) { return String(__novaHost.hmacSha256(String(k), String(d))); },
                hkdfSha256: function(ikm, salt, info, outLen) {
                    return String(__novaHost.hkdfSha256(String(ikm), salt == null ? null : String(salt), String(info || ""), Number(outLen || 32)));
                },
                aes256GcmDecrypt: function(k, n, ct, tag, aad) {
                    return String(__novaHost.aes256GcmDecrypt(String(k), String(n), String(ct), String(tag), aad == null ? null : String(aad)));
                },
                aes256GcmEncrypt: function(k, n, pt, aad) {
                    return JSON.parse(String(__novaHost.aes256GcmEncrypt(String(k), String(n), String(pt), aad == null ? null : String(aad))));
                },
                base64Encode: function(s) { return String(__novaHost.base64Encode(String(s))); },
                base64Decode: function(s) { return String(__novaHost.base64Decode(String(s))); },
                base64DecodeStrict: function(s) { return String(__novaHost.base64DecodeStrict(String(s))); },
                base64UrlEncode: function(b) { return String(__novaHost.base64UrlEncode(String(b))); },
                base64UrlDecode: function(s) { return String(__novaHost.base64UrlDecode(String(s))); },
                utf8ToBytes: function(s) { return String(__novaHost.utf8ToBytes(String(s))); },
                bytesToUtf8: function(b) { return String(__novaHost.bytesToUtf8(String(b))); },
                inflateRaw: function(b, maxBytes) { return String(__novaHost.inflateRaw(String(b), Number(maxBytes || 65536))); },
                randomBytes: function(n) { return String(__novaHost.randomBytes(Number(n || 16))); }
            }),
            yaml: Object.freeze({
                parse: function(s) { return JSON.parse(String(__novaHost.yamlParse(String(s)))); },
                stringify: function(o) { return String(__novaHost.yamlStringify(JSON.stringify(o))); }
            }),
            secret: Object.freeze({
                get: function(k) {
                    var v = __novaHost.secretGet(String(k));
                    return v == null ? null : String(v);
                },
                set: function(k, v) { __novaHost.secretSet(String(k), String(v)); },
                delete: function(k) { __novaHost.secretDelete(String(k)); }
            }),
            device: Object.freeze({
                id: function() { return String(__novaHost.deviceId()); }
            }),
            log: function(msg) { __novaHost.log(String(msg)); }
        });
    """.trimIndent()
}
