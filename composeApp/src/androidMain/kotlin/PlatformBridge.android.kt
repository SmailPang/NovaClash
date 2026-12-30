import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.util.Base64
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.remember
import top.yukonga.miuix.kmp.nav.core.NavKey
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.navigationevent.NavigationEventInfo
import androidx.navigationevent.compose.NavigationBackHandler
import androidx.navigationevent.compose.rememberNavigationEventState
import com.novaclash.android.liquid.FloatingBottomBar
import com.novaclash.android.liquid.FloatingBottomBarItem
import top.yukonga.miuix.kmp.basic.Icon
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.blur.Backdrop
import top.yukonga.miuix.kmp.material.isRuntimeShaderSupported
import top.yukonga.miuix.kmp.nav.core.NavDisplay
import top.yukonga.miuix.kmp.nav.core.NavDisplayEffects
import top.yukonga.miuix.kmp.nav.core.rememberNavSystemCornerRadius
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

actual fun isMacOS(): Boolean = false

@Composable
actual fun PlatformBackHandler(enabled: Boolean, onBack: () -> Unit) {
    NavigationBackHandler(
        state = rememberNavigationEventState(NavigationEventInfo.None),
        isBackEnabled = enabled,
        onBackCompleted = onBack,
    )
}

@Composable
actual fun PlatformUltraNavigationBar(
    items: List<Pair<String, ImageVector>>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    backdrop: Backdrop,
    modifier: Modifier,
) {
    val bottomPadding = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
        .let { inset -> if (inset != 0.dp) 8.dp + inset else 24.dp }
    FloatingBottomBar(
        modifier = modifier
            .pointerInput(Unit) { detectTapGestures { } }
            .padding(start = 24.dp, end = 24.dp, bottom = bottomPadding),
        selectedIndex = selectedIndex,
        onSelected = onSelect,
        backdrop = backdrop,
        tabsCount = items.size,
        isBlurEnabled = isRuntimeShaderSupported(),
    ) { activateTab ->
        items.forEachIndexed { index, (label, icon) ->
            FloatingBottomBarItem(
                selected = selectedIndex == index,
                onClick = { activateTab(index) },
                modifier = Modifier.defaultMinSize(minWidth = 72.dp),
            ) {
                Icon(imageVector = icon, contentDescription = label)
                Text(
                    text = label,
                    fontSize = 11.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

private data class SubpageNavKey(val route: String) : NavKey

@Composable
actual fun PlatformSubpageHost(
    backStack: List<String>,
    onBack: () -> Unit,
    content: @Composable (String) -> Unit,
) {
    val navBackStack = remember {
        mutableStateListOf<NavKey>().apply {
            backStack.forEach { add(SubpageNavKey(it)) }
        }
    }
    LaunchedEffect(backStack) {
        val target = backStack.map { SubpageNavKey(it) }
        if (navBackStack.toList() != target) {
            while (navBackStack.size > target.size) {
                navBackStack.removeAt(navBackStack.lastIndex)
            }
            for (i in target.indices) {
                if (i < navBackStack.size) {
                    if (navBackStack[i] != target[i]) navBackStack[i] = target[i]
                } else {
                    navBackStack.add(target[i])
                }
            }
        }
    }
    NavDisplay(
        backStack = navBackStack,
        effects = NavDisplayEffects(cornerClipRadius = rememberNavSystemCornerRadius()),
        onBack = onBack,
    ) {
        entry<SubpageNavKey> { key ->
            content(key.route)
        }
    }
}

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
            val size = 128
            val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(bmp)
            val clipPath = android.graphics.Path().apply {
                addCircle(size / 2f, size / 2f, size / 2f, android.graphics.Path.Direction.CW)
            }
            canvas.clipPath(clipPath)
            val p = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }

            fun drawStar(cx: Float, cy: Float, r: Float, color: Int) {
                p.color = color
                val star = android.graphics.Path()
                for (i in 0 until 10) {
                    val rad = Math.toRadians((-90.0 + i * 36.0))
                    val dist = if (i % 2 == 0) r else r * 0.382f
                    val x = cx + (kotlin.math.cos(rad) * dist).toFloat()
                    val y = cy + (kotlin.math.sin(rad) * dist).toFloat()
                    if (i == 0) star.moveTo(x, y) else star.lineTo(x, y)
                }
                star.close()
                canvas.drawPath(star, p)
            }

            when (key) {
                "CN" -> {
                    p.color = 0xFFDE2910.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), p)
                    drawStar(36f, 40f, 16f, 0xFFFFDE00.toInt())
                    drawStar(62f, 22f, 5.5f, 0xFFFFDE00.toInt())
                    drawStar(72f, 34f, 5.5f, 0xFFFFDE00.toInt())
                    drawStar(72f, 50f, 5.5f, 0xFFFFDE00.toInt())
                    drawStar(62f, 62f, 5.5f, 0xFFFFDE00.toInt())
                }
                "JP" -> {
                    p.color = 0xFFFFFFFF.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), p)
                    p.color = 0xFFBC002D.toInt()
                    canvas.drawCircle(size / 2f, size / 2f, size * 0.28f, p)
                }
                "US" -> {
                    val stripeH = size / 13f
                    for (i in 0 until 13) {
                        p.color = if (i % 2 == 0) 0xFFB22234.toInt() else 0xFFFFFFFF.toInt()
                        canvas.drawRect(0f, i * stripeH, size.toFloat(), (i + 1) * stripeH, p)
                    }
                    p.color = 0xFF3C3B6E.toInt()
                    canvas.drawRect(0f, 0f, size * 0.52f, stripeH * 7f, p)
                    for (r in 0 until 4) {
                        for (c in 0 until 5) {
                            drawStar(12f + c * 11f, 10f + r * 14f, 3.2f, 0xFFFFFFFF.toInt())
                        }
                    }
                }
                "HK" -> {
                    p.color = 0xFFDE2910.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), p)
                    p.color = 0xFFFFFFFF.toInt()
                    for (i in 0 until 5) {
                        val rad = Math.toRadians((-90.0 + i * 72.0))
                        val cx = size / 2f + (kotlin.math.cos(rad) * 20f).toFloat()
                        val cy = size / 2f + (kotlin.math.sin(rad) * 20f).toFloat()
                        canvas.drawCircle(cx, cy, 11f, p)
                    }
                    p.color = 0xFFDE2910.toInt()
                    canvas.drawCircle(size / 2f, size / 2f, 6f, p)
                }
                "TW" -> {
                    p.color = 0xFFFE0000.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), p)
                    p.color = 0xFF000095.toInt()
                    canvas.drawRect(0f, 0f, size * 0.54f, size * 0.52f, p)
                    drawStar(36f, 34f, 15f, 0xFFFFFFFF.toInt())
                    p.color = 0xFF000095.toInt()
                    canvas.drawCircle(36f, 34f, 9f, p)
                    p.color = 0xFFFFFFFF.toInt()
                    canvas.drawCircle(36f, 34f, 7f, p)
                }
                "SG" -> {
                    p.color = 0xFFEF3340.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size / 2f, p)
                    p.color = 0xFFFFFFFF.toInt()
                    canvas.drawRect(0f, size / 2f, size.toFloat(), size.toFloat(), p)
                    p.color = 0xFFFFFFFF.toInt()
                    canvas.drawCircle(42f, 34f, 16f, p)
                    p.color = 0xFFEF3340.toInt()
                    canvas.drawCircle(48f, 34f, 14f, p)
                    drawStar(64f, 24f, 4.2f, 0xFFFFFFFF.toInt())
                    drawStar(74f, 32f, 4.2f, 0xFFFFFFFF.toInt())
                    drawStar(70f, 44f, 4.2f, 0xFFFFFFFF.toInt())
                    drawStar(58f, 44f, 4.2f, 0xFFFFFFFF.toInt())
                    drawStar(54f, 32f, 4.2f, 0xFFFFFFFF.toInt())
                }
                "KR" -> {
                    p.color = 0xFFFFFFFF.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), p)
                    val rect = android.graphics.RectF(36f, 36f, 92f, 92f)
                    p.color = 0xFFCD2E3A.toInt()
                    canvas.drawArc(rect, 180f, 180f, true, p)
                    p.color = 0xFF0047A0.toInt()
                    canvas.drawArc(rect, 0f, 180f, true, p)
                    p.color = 0xFFCD2E3A.toInt()
                    canvas.drawCircle(50f, 64f, 14f, p)
                    p.color = 0xFF0047A0.toInt()
                    canvas.drawCircle(78f, 64f, 14f, p)
                }
                "DE" -> {
                    p.color = 0xFF000000.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size / 3f, p)
                    p.color = 0xFFDD0000.toInt()
                    canvas.drawRect(0f, size / 3f, size.toFloat(), size * 2f / 3f, p)
                    p.color = 0xFFFFCE00.toInt()
                    canvas.drawRect(0f, size * 2f / 3f, size.toFloat(), size.toFloat(), p)
                }
                "GB" -> {
                    p.color = 0xFF012169.toInt()
                    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), p)
                    p.style = Paint.Style.STROKE
                    p.color = 0xFFFFFFFF.toInt()
                    p.strokeWidth = 22f
                    canvas.drawLine(0f, 0f, size.toFloat(), size.toFloat(), p)
                    canvas.drawLine(size.toFloat(), 0f, 0f, size.toFloat(), p)
                    p.color = 0xFFC8102E.toInt()
                    p.strokeWidth = 10f
                    canvas.drawLine(0f, 0f, size.toFloat(), size.toFloat(), p)
                    canvas.drawLine(size.toFloat(), 0f, 0f, size.toFloat(), p)
                    p.style = Paint.Style.FILL
                    p.color = 0xFFFFFFFF.toInt()
                    canvas.drawRect(0f, size / 2f - 16f, size.toFloat(), size / 2f + 16f, p)
                    canvas.drawRect(size / 2f - 16f, 0f, size / 2f + 16f, size.toFloat(), p)
                    p.color = 0xFFC8102E.toInt()
                    canvas.drawRect(0f, size / 2f - 9f, size.toFloat(), size / 2f + 9f, p)
                    canvas.drawRect(size / 2f - 9f, 0f, size / 2f + 9f, size.toFloat(), p)
                }
                else -> {
                    p.color = when (key) {
                        "FR", "NL", "AU", "NZ", "EU", "UN" -> 0xFF1D4ED8.toInt()
                        "CA", "ID", "MY", "TH", "VN", "TR", "CH" -> 0xFFDC2626.toInt()
                        "IN", "BR", "IT", "IE", "MX", "SA" -> 0xFF15803D.toInt()
                        else -> 0xFF334155.toInt()
                    }
                    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), p)
                    val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                        color = 0xFFFFFFFF.toInt()
                        textSize = 44f
                        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
                        textAlign = Paint.Align.CENTER
                    }
                    val fm = textPaint.fontMetrics
                    val baseline = size / 2f - (fm.ascent + fm.descent) / 2f
                    canvas.drawText(key, size / 2f, baseline, textPaint)
                }
            }

            bmp.asImageBitmap().also { flagCache[key] = it }
        }.getOrNull()
    }
}
