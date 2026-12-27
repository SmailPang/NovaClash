import kotlinx.serialization.json.*

val emptyObject = JsonObject(emptyMap())
fun obj(vararg pairs: Pair<String, JsonElement>) = JsonObject(mapOf(*pairs))
fun JsonElement?.str() = (this as? JsonPrimitive)?.contentOrNull.orEmpty()
fun JsonElement?.record() = this as? JsonObject ?: emptyObject
fun JsonElement?.array() = this as? JsonArray ?: JsonArray(emptyList())
fun JsonObject.text(key: String) = get(key).str()
fun JsonObject.flag(key: String) = text(key) == "true"
fun JsonObject.rows(key: String) = get(key).array().filterIsInstance<JsonObject>()
fun JsonObject.changed(key: String, value: JsonElement) = JsonObject(this + (key to value))

data class ClashSnapshot(
    val running: Boolean = false,
    val coreRunning: Boolean = false,
    val starting: Boolean = false,
    val startupError: String = "",
    val uptimeSeconds: Long = 0L,
    val settings: JsonObject = emptyObject,
    val profiles: List<JsonObject> = emptyList(),
    val active: String = "",
    val proxies: JsonObject = emptyObject,
    val rules: List<JsonObject> = emptyList(),
    val connections: List<JsonObject> = emptyList(),
    val plugins: List<JsonObject> = emptyList(),
    val proxyProviders: List<JsonObject> = emptyList(),
    val ruleProviders: List<JsonObject> = emptyList()
) {
    val current = profiles.find { it.text("id") == active }
    val groups: Map<String, JsonElement> by lazy {
        val allGroups = proxies.filterValues { it.record()["all"] != null }
        val nonGlobal = if (allGroups.size > 1) allGroups.filterKeys { it != "GLOBAL" } else allGroups
        val globalOrder = proxies["GLOBAL"].record()["all"].array().map { it.str() }
        if (globalOrder.isEmpty()) nonGlobal
        else {
            val ordered = linkedMapOf<String, JsonElement>()
            for (name in globalOrder) {
                nonGlobal[name]?.let { ordered[name] = it }
            }
            for ((name, value) in nonGlobal) {
                if (name !in ordered) ordered[name] = value
            }
            ordered
        }
    }
}
val modes = listOf("rule", "global", "direct")
val themes = listOf("跟随系统", "浅色", "深色")
