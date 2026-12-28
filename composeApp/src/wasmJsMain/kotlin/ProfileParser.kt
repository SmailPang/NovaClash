@file:OptIn(ExperimentalWasmJsInterop::class)

import kotlinx.serialization.json.*
import kotlin.js.JsModule
import kotlin.io.encoding.Base64

@JsModule("yaml")
private external object YAML {
    fun parse(source: String): JsAny?
}

@JsFun("v => JSON.stringify(v ?? null)")
private external fun stringify(v: JsAny?): String

@JsFun("""raw => {
    try {
        let value=raw.trim(), name='';
        if(value.length>8192 || /[\r\n\0\\]/.test(value)) return '';
        const link=new URL(value);
        if(['clash:', 'clash-verge:', 'flclash:'].includes(link.protocol)) {
            if(!['install-config','import',''].includes(link.hostname) ||
               link.searchParams.getAll('url').length!==1) return '';
            value=link.searchParams.get('url').trim();
            name=(link.searchParams.get('name')||'').trim().slice(0,80);
        }
        if(!/^https?:\/\//i.test(value) || /[\r\n\0\\]/.test(value)) return '';
        const target=new URL(value);
        if(!target.hostname || target.username || target.password) return '';
        return JSON.stringify({url:target.href, name:name || target.hostname});
    } catch { return ''; }
}""")
private external fun parseLink(raw: String): String

actual fun subscriptionLink(input: String): JsonObject {
    val link = parseLink(input)
    require(link.isNotEmpty()) { "请输入有效的 HTTP(S) 订阅或 Clash 分享链接" }
    return Json.parseToJsonElement(link).jsonObject
}

@JsFun("""(url, ok, fail) => {
    const readResp = async r => {
        if(!r.ok) throw new Error('HTTP ' + r.status);
        const body = await r.text();
        if(body.length > 8388608) throw new Error('配置文件过大');
        return body;
    };
    const proxyUrl = '/api/fetch-subscription?url=' + encodeURIComponent(url);
    fetch(proxyUrl, {signal: AbortSignal.timeout(20000)})
      .then(async r => {
          if (r.status === 404) {
              const direct = await fetch(url, {credentials:'omit',referrerPolicy:'no-referrer',signal:AbortSignal.timeout(20000)});
              return readResp(direct);
          }
          return readResp(r);
      })
      .then(body => ok(body))
      .catch(e => fail('下载失败：' + (e && e.message ? e.message : '请检查网络或订阅地址')));
}""")
private external fun fetchJs(url: String, ok: (String) -> Unit, fail: (String) -> Unit)

actual suspend fun download(url: String): String = asyncString { ok, fail -> fetchJs(url, ok, fail) }

@JsFun("""s => { try { return decodeURIComponent(s); } catch { return ''; } }""")
private external fun decoded(s: String): String

private fun unwrap(source: String): String {
    val compact = source.filterNot { it.isWhitespace() }.replace('-', '+').replace('_', '/')
    return runCatching {
        Base64.decode(compact.padEnd((compact.length + 3) / 4 * 4, '=')).decodeToString(throwOnInvalidSequence = true)
    }.getOrDefault(source)
}

actual fun previewProfile(id: String, name: String, url: String, body: String): JsonObject {
    val source = unwrap(body).trim().removePrefix("\uFEFF")
    val nodes = linkedMapOf<String, JsonElement>()
    val lines = source.lines().map { it.trim() }.filter { it.isNotBlank() && !it.startsWith("#") }
    val links = Regex("(?i)^(ss|ssr|trojan|vmess|vless|hysteria2?|hy2|tuic|anytls|wireguard)://.+")
    val doc = if (lines.isNotEmpty() && lines.all(links::matches)) {
        lines.forEachIndexed { index, line ->
            val type = line.substringBefore(":")
            val label = decoded(line.substringAfter('#', "")).ifBlank { "$type " + (index + 1) }
            nodes[if (label in nodes) "$label #$index" else label] = obj("type" to JsonPrimitive(type))
        }
        emptyObject
    } else {
        runCatching { Json.parseToJsonElement(stringify(YAML.parse(source))).jsonObject }
            .getOrElse { error("无法解析配置，请检查 YAML 或 Base64 内容") }
    }
    doc.rows("proxies").forEach {
        val label = it.text("name")
        require(label.isNotBlank() && it.text("type").isNotBlank()) { "节点缺少名称或协议" }
        nodes[label] = obj("type" to JsonPrimitive(it.text("type")))
    }
    val count = nodes.size
    fun group(label: String, type: String, choices: JsonArray) {
        nodes[label] = obj("type" to JsonPrimitive(type), "all" to choices,
            "now" to (choices.firstOrNull() ?: JsonNull))
    }
    doc.rows("proxy-groups").forEach {
        group(it.text("name"), if (it.text("type") == "select") "Selector" else it.text("type"), it["proxies"].array())
    }
    if (count > 0 && nodes.size == count) group("GLOBAL", "Selector", JsonArray(nodes.keys.map { JsonPrimitive(it) }))
    val rules = doc["rules"].array().map {
        val parts = it.str().split(',').map { part -> part.trim() }.dropLastWhile { part -> part == "no-resolve" }
        obj("kind" to JsonPrimitive(parts.firstOrNull().orEmpty()),
            "value" to JsonPrimitive(parts.drop(1).dropLast(1).joinToString(",")),
            "policy" to JsonPrimitive(parts.lastOrNull().orEmpty()))
    }
    require(nodes.isNotEmpty() || rules.isNotEmpty() || doc["proxy-providers"].record().isNotEmpty()) { "未找到节点、策略组或规则" }
    return buildJsonObject {
        put("id", id); put("name", name); put("url", url)
        put("proxies", count); put("groups", nodes.size - count); put("rules", rules.size)
        put("nodes", JsonObject(nodes)); put("entries", JsonArray(rules))
    }
}
