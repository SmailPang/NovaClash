import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.util.Base64
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import com.novaclash.android.AndroidBackend
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

private const val PREFS_NAME = "novaclash_prefs"
private val bridgeScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
private val flagCache = ConcurrentHashMap<String, ImageBitmap>()

actual fun isMobile(): Boolean = true

actual fun isDesktop(): Boolean = true

actual fun currentWindowLabel(): String = "main"

actual suspend fun invoke(cmd: String, args: JsonObject): JsonElement =
    AndroidBackend.dispatch(cmd, args)

actual suspend fun pickYaml(): JsonObject? {
    val bridge = AndroidBackend.activityBridge ?: return null
    val (name, bytes) = bridge.pickDocument(
        arrayOf("application/x-yaml", "text/yaml", "text/plain", "*/*")
    ) ?: return null
    require(bytes.size <= 8 * 1024 * 1024) { "请选择不超过 8 MB 的 YAML 文件" }
    val yaml = bytes.toString(StandardCharsets.UTF_8)
    return obj("name" to JsonPrimitive(name), "yaml" to JsonPrimitive(yaml))
}

actual suspend fun pickImage(): JsonObject? {
    val bridge = AndroidBackend.activityBridge ?: return null
    val (name, bytes) = bridge.pickDocument(arrayOf("image/*")) ?: return null
    require(bytes.size <= 16 * 1024 * 1024) { "请选择不超过 16 MB 的图片" }
    return withContext(Dispatchers.Default) {
        val raw = BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
            ?: error("无法解析所选图片")
        val maxSide = 1600
        val scaled = if (raw.width > maxSide || raw.height > maxSide) {
            val ratio = min(maxSide.toFloat() / raw.width, maxSide.toFloat() / raw.height)
            val w = max(1, (raw.width * ratio).roundToInt())
            val h = max(1, (raw.height * ratio).roundToInt())
            Bitmap.createScaledBitmap(raw, w, h, true).also {
                if (it !== raw) raw.recycle()
            }
        } else {
            raw
        }
        val out = ByteArrayOutputStream()
        scaled.compress(Bitmap.CompressFormat.JPEG, 86, out)
        scaled.recycle()
        val b64 = Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP)
        obj("name" to JsonPrimitive(name), "base64" to JsonPrimitive(b64))
    }
}

actual suspend fun pickPluginFile(): JsonObject? {
    val bridge = AndroidBackend.activityBridge ?: return null
    val (name, bytes) = bridge.pickDocument(arrayOf("*/*")) ?: return null
    require(bytes.size <= 32 * 1024 * 1024) { "请选择不超过 32 MB 的插件文件" }
    val b64 = Base64.encodeToString(bytes, Base64.NO_WRAP)
    return obj(
        "name" to JsonPrimitive(name),
        "size" to JsonPrimitive(bytes.size),
        "base64" to JsonPrimitive(b64)
    )
}

actual suspend fun pickBackupFile(): String {
    val bridge = AndroidBackend.activityBridge ?: return ""
    val (_, bytes) = bridge.pickDocument(
        arrayOf("text/plain", "application/octet-stream", "*/*")
    ) ?: return ""
    require(bytes.size <= 32 * 1024 * 1024) { "备份文件过大" }
    return bytes.toString(StandardCharsets.UTF_8)
}

actual fun downloadTextFile(filename: String, content: String) {
    val bridge = AndroidBackend.activityBridge ?: return
    bridgeScope.launch {
        runCatching { bridge.saveDocument(filename, content) }
    }
}

actual fun readLocal(key: String): String {
    val ctx = AndroidBackend.appContext ?: return ""
    return runCatching {
        ctx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE).getString(key, "").orEmpty()
    }.getOrDefault("")
}

actual fun writeLocal(key: String, value: String): Boolean {
    val ctx = AndroidBackend.appContext ?: return false
    return runCatching {
        ctx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(key, value)
            .apply()
        true
    }.getOrDefault(false)
}

actual fun newId(): String = UUID.randomUUID().toString()

actual fun nowEpochSeconds(): Double = (System.currentTimeMillis() / 1000L).toDouble()

actual fun formatDate(sec: Double): String {
    if (sec <= 0.0 || sec.isNaN()) return "长期有效"
    val fmt = SimpleDateFormat("yyyy-MM-dd", Locale.US)
    return fmt.format(Date((sec * 1000.0).toLong()))
}

actual fun formatRelativeTime(sec: Double): String {
    if (sec <= 0.0 || sec.isNaN()) return "未更新"
    val diff = max(1L, floor(System.currentTimeMillis() / 1000.0 - sec).toLong())
    if (diff < 60L) return "${diff}秒前"
    val mins = diff / 60L
    if (mins < 60L) return "${mins}分钟前"
    val hours = mins / 60L
    if (hours < 24L) return "${hours}小时前"
    val days = hours / 24L
    if (days <= 30L) return "${days}天前"
    return "大于30天"
}

actual suspend fun download(url: String): String =
    AndroidBackend.downloadWithHeaders(url).first

actual fun subscriptionLink(input: String): JsonObject =
    AndroidBackend.parseSubscriptionLink(input)

actual fun previewProfile(id: String, name: String, url: String, body: String): JsonObject =
    AndroidBackend.previewProfileInternal(id, name, url, body)

actual fun decodeBase64Image(base64: String): ImageBitmap? {
    if (base64.isBlank()) return null
    return runCatching {
        val bytes = Base64.decode(base64, Base64.DEFAULT)
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
    }.getOrNull()
}

actual suspend fun loadSvgFlag(code: String): ImageBitmap? {
    val key = code.trim().uppercase(Locale.US).ifBlank { "UN" }.take(2)
    flagCache[key]?.let { return it }
    return withContext(Dispatchers.Default) {
        runCatching {
            val size = 96
            val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(bmp)
            val bgColor = when (key) {
                "CN", "HK", "TW", "SG", "JP", "VN", "TR", "CH" -> 0xFFDE2910.toInt()
                "US", "GB", "AU", "NZ", "FR", "NL", "KR", "EU", "UN" -> 0xFF1D4ED8.toInt()
                "DE", "BE", "ES", "SE", "UA" -> 0xFFD97706.toInt()
                "CA", "PL", "ID", "MY", "TH" -> 0xFFDC2626.toInt()
                "IN", "BR", "IT", "IE", "MX", "SA" -> 0xFF15803D.toInt()
                else -> 0xFF334155.toInt()
            }
            val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = bgColor
                style = Paint.Style.FILL
            }
            canvas.drawCircle(size / 2f, size / 2f, size / 2f, bgPaint)

            val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = 0xFFFFFFFF.toInt()
                textSize = 36f
                typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
                textAlign = Paint.Align.CENTER
            }
            val fm = textPaint.fontMetrics
            val baseline = size / 2f - (fm.ascent + fm.descent) / 2f
            canvas.drawText(key, size / 2f, baseline, textPaint)

            bmp.asImageBitmap().also { flagCache[key] = it }
        }.getOrNull()
    }
}
