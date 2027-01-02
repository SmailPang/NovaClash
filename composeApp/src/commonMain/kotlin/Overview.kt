import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.verticalScroll
import top.yukonga.miuix.kmp.basic.verticalScrollBar
import top.yukonga.miuix.kmp.interfaces.ExperimentalScrollBarApi
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlin.math.hypot
import kotlinx.serialization.json.*
import top.yukonga.miuix.kmp.basic.*
import top.yukonga.miuix.kmp.icon.MiuixIcons
import top.yukonga.miuix.kmp.icon.symbol.Delete
import top.yukonga.miuix.kmp.icon.symbol.Edit
import top.yukonga.miuix.kmp.icon.symbol.Hide
import top.yukonga.miuix.kmp.icon.symbol.Pause
import top.yukonga.miuix.kmp.icon.symbol.Play
import top.yukonga.miuix.kmp.icon.symbol.Refresh
import top.yukonga.miuix.kmp.icon.symbol.Show
import top.yukonga.miuix.kmp.preference.SwitchPreference as SuperSwitch
import top.yukonga.miuix.kmp.preference.ArrowPreference as SuperArrow
import top.yukonga.miuix.kmp.preference.OverlayDropdownPreference as SuperDropdown
import top.yukonga.miuix.kmp.symbol.toImageVector
import top.yukonga.miuix.kmp.window.WindowCascadingListPopup
import top.yukonga.miuix.kmp.window.WindowDialog
import top.yukonga.miuix.kmp.theme.MiuixTheme
import kotlin.math.roundToInt

data class IpSnapshot(
    val countryCode: String,
    val ip: String,
    val ipType: String,
    val purity: String,
    val provider: String,
)

private fun resolveLocalIpSnapshot(): IpSnapshot =
    IpSnapshot("CN", "223.104.147.62", "住宅", "普通", "中国电信 (China Telecom)")

private fun resolveIpSnapshot(nodeName: String): IpSnapshot = when {
    nodeName.contains("台湾") -> IpSnapshot("TW", "114.32.186.42", "住宅", "优质", "Chunghwa Telecom (HiNet)")
    nodeName.contains("日本") -> IpSnapshot("JP", "153.246.88.19", "机房", "优质", "NTT Communications")
    nodeName.contains("新加坡") -> IpSnapshot("SG", "103.214.112.67", "机房", "普通", "Singtel Fiber")
    nodeName.contains("美国") -> IpSnapshot("US", "23.162.40.118", "住宅", "优质", "AT&T Services")
    else -> IpSnapshot("HK", "103.152.220.84", "机房", "优质", "HKBN Enterprise Solutions")
}

private fun formatUptime(seconds: Long): String {
    val h = seconds / 3600
    val m = (seconds % 3600) / 60
    val s = seconds % 60
    fun pad(v: Long) = if (v < 10) "0$v" else "$v"
    return "${pad(h)}:${pad(m)}:${pad(s)}"
}

private val flagBitmapCache = mutableMapOf<String, ImageBitmap>()

@Composable
private fun CountryFlagIcon(
    code: String,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
) {
    val key = code.lowercase().ifBlank { "cn" }
    var bitmap by remember(key) { mutableStateOf(flagBitmapCache[key]) }

    LaunchedEffect(key) {
        if (bitmap == null) {
            val decoded = loadSvgFlag(key)
            if (decoded != null) {
                flagBitmapCache[key] = decoded
                bitmap = decoded
            }
        }
    }

    Box(
        modifier = modifier
            .size(46.dp)
            .clip(CircleShape)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier),
        contentAlignment = Alignment.Center
    ) {
        val bmp = bitmap
        if (bmp != null) {
            Image(
                bitmap = bmp,
                contentDescription = code,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize()
            )
        } else {
            Surface(
                modifier = Modifier.fillMaxSize(),
                shape = CircleShape,
                color = MiuixTheme.colorScheme.secondaryContainer
            ) {}
        }
    }
}

@Composable
private fun IpTag(text: String, bgColor: Color, textColor: Color) {
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = bgColor
    ) {
        Text(
            text = text,
            style = MiuixTheme.textStyles.footnote2,
            color = textColor,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            maxLines = 1
        )
    }
}

private fun formatSpeed(bytesPerSec: Double): String {
    if (bytesPerSec <= 0.0) return "0 B/s"
    val units = listOf("B/s", "KB/s", "MB/s", "GB/s")
    var v = bytesPerSec
    var i = 0
    while (v >= 1024.0 && i < units.lastIndex) {
        v /= 1024.0
        i++
    }
    val rounded = (v * 10.0).roundToInt() / 10.0
    return if (i == 0) "${v.roundToInt()} ${units[i]}" else "$rounded ${units[i]}"
}

@Composable
private fun DualTrafficChart(
    downHistory: List<Float>,
    upHistory: List<Float>,
    scrollPhase: Float,
    smoothMax: Float,
    downColor: Color,
    upColor: Color,
    gridColor: Color,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier) {
        val w = size.width
        val h = size.height
        if (w <= 0f || h <= 0f) return@Canvas

        // Subtle horizontal guide lines
        for (i in 1..2) {
            val y = h * i / 3f
            drawLine(
                color = gridColor,
                start = Offset(0f, y),
                end = Offset(w, y),
                strokeWidth = 1.dp.toPx()
            )
        }

        val maxVal = smoothMax.coerceAtLeast(1024f * 128f)

        clipRect(left = 0f, top = 0f, right = w, bottom = h) {
            fun drawSeries(values: List<Float>, color: Color) {
                if (values.size < 3) return
                // Visible spans (values.size - 2) segments; extra point on right glides smoothly in
                val visibleSegments = (values.size - 2).coerceAtLeast(1)
                val stepX = w / visibleSegments
                val topPad = 6.dp.toPx()
                val botPad = 3.dp.toPx()
                val usableH = (h - topPad - botPad).coerceAtLeast(1f)

                val pts = values.mapIndexed { idx, v ->
                    val x = (idx - scrollPhase) * stepX
                    val ratio = (v / maxVal).coerceIn(0f, 1f)
                    val y = topPad + usableH * (1f - ratio)
                    Offset(x, y)
                }

                val linePath = Path().apply {
                    moveTo(pts.first().x, pts.first().y)
                    for (i in 0 until pts.lastIndex) {
                        val p0 = pts[i]
                        val p1 = pts[i + 1]
                        val cx = (p0.x + p1.x) / 2f
                        cubicTo(cx, p0.y, cx, p1.y, p1.x, p1.y)
                    }
                }

                val fillPath = Path().apply {
                    addPath(linePath)
                    lineTo(pts.last().x, h)
                    lineTo(pts.first().x, h)
                    close()
                }

                drawPath(
                    path = fillPath,
                    brush = Brush.verticalGradient(
                        colors = listOf(color.copy(alpha = 0.24f), color.copy(alpha = 0.0f)),
                        startY = topPad,
                        endY = h
                    )
                )
                drawPath(
                    path = linePath,
                    color = color,
                    style = Stroke(
                        width = 2.2.dp.toPx(),
                        cap = StrokeCap.Round,
                        join = StrokeJoin.Round
                    )
                )
            }

            drawSeries(upHistory, upColor)
            drawSeries(downHistory, downColor)
        }
    }
}

@Composable
private fun TrafficCard(app: ClashStore, active: Boolean, modifier: Modifier = Modifier) {
    val downColor = Color(0xFF3482FF)
    val upColor = Color(0xFF8B5CF6)
    val gridColor = MiuixTheme.colorScheme.dividerLine.copy(alpha = 0.45f)

    val sampleCount = 22
    val downHistory = remember(app.native) {
        if (app.native) mutableStateListOf<Float>().apply { repeat(sampleCount) { add(0f) } }
        else mutableStateListOf(
            620_000f, 840_000f, 1_120_000f, 1_380_000f, 1_240_000f, 1_640_000f, 2_080_000f,
            1_850_000f, 2_320_000f, 2_120_000f, 1_680_000f, 1_950_000f, 2_480_000f, 2_310_000f,
            1_890_000f, 2_240_000f, 2_460_000f, 2_050_000f, 1_820_000f, 2_180_000f, 2_340_000f, 2_150_000f
        )
    }
    val upHistory = remember(app.native) {
        if (app.native) mutableStateListOf<Float>().apply { repeat(sampleCount) { add(0f) } }
        else mutableStateListOf(
            160_000f, 210_000f, 260_000f, 290_000f, 240_000f, 340_000f, 410_000f,
            360_000f, 480_000f, 420_000f, 310_000f, 360_000f, 510_000f, 440_000f,
            340_000f, 420_000f, 460_000f, 380_000f, 330_000f, 390_000f, 430_000f, 400_000f
        )
    }

    var scrollPhase by remember { mutableFloatStateOf(0f) }
    var smoothMax by remember(app.native) { mutableFloatStateOf(if (app.native) 1024f * 256f else 2_900_000f) }
    var displayDown by remember(app.native) { mutableDoubleStateOf(if (app.native) 0.0 else 2_150_000.0) }
    var displayUp by remember(app.native) { mutableDoubleStateOf(if (app.native) 0.0 else 400_000.0) }
    var nativeDown by remember { mutableFloatStateOf(0f) }
    var nativeUp by remember { mutableFloatStateOf(0f) }
    var seeded by remember { mutableStateOf(false) }
    var sampleTick by remember { mutableIntStateOf(0) }

    // Poll real Tauri traffic every 1s only in native mode
    LaunchedEffect(active, app.native) {
        if (!app.native) return@LaunchedEffect
        seeded = false
        while (true) {
            if (active) {
                runCatching {
                    val t = invoke("traffic").record()
                    nativeDown = (t["download"]?.jsonPrimitive?.doubleOrNull ?: 0.0).toFloat()
                    nativeUp = (t["upload"]?.jsonPrimitive?.doubleOrNull ?: 0.0).toFloat()
                    if (!seeded) {
                        val samples = t.rows("samples")
                        if (samples.isNotEmpty()) {
                            val recent = samples.takeLast(sampleCount)
                            val pad = sampleCount - recent.size
                            downHistory.clear()
                            upHistory.clear()
                            repeat(pad) { downHistory.add(0f); upHistory.add(0f) }
                            recent.forEach { pt ->
                                downHistory.add((pt["download"]?.jsonPrimitive?.doubleOrNull ?: 0.0).toFloat())
                                upHistory.add((pt["upload"]?.jsonPrimitive?.doubleOrNull ?: 0.0).toFloat())
                            }
                            seeded = true
                        }
                    }
                }
            } else {
                nativeDown = 0f
                nativeUp = 0f
            }
            delay(1000)
        }
    }

    // Update displayed numeric speed once per second so digits stay crisp & readable
    LaunchedEffect(active) {
        if (!active) {
            displayDown = 0.0
            displayUp = 0.0
            return@LaunchedEffect
        }
        displayDown = (downHistory.lastOrNull() ?: 0f).toDouble()
        displayUp = (upHistory.lastOrNull() ?: 0f).toDouble()
        while (true) {
            delay(1000)
            displayDown = (downHistory.lastOrNull() ?: 0f).toDouble()
            displayUp = (upHistory.lastOrNull() ?: 0f).toDouble()
        }
    }

    // 60fps continuous sub-pixel conveyor belt animation (Dove-smooth!)
    LaunchedEffect(active, app.native) {
        val stepDurationNanos = 550_000_000.0 // 550ms per curve segment for ultra-fluid motion
        var lastFrameNanos = withFrameNanos { it }
        while (true) {
            val nowNanos = withFrameNanos { it }
            val dtNanos = (nowNanos - lastFrameNanos).coerceIn(0L, 100_000_000L)
            lastFrameNanos = nowNanos

            val nextPhase = scrollPhase + (dtNanos / stepDurationNanos).toFloat()
            if (nextPhase >= 1f) {
                sampleTick++
                val nextDown: Float
                val nextUp: Float
                if (active) {
                    if (app.native) {
                        nextDown = nativeDown
                        nextUp = nativeUp
                    } else {
                        val t = sampleTick * 0.42
                        val targetD = 1_900_000f +
                            kotlin.math.sin(t).toFloat() * 720_000f +
                            kotlin.math.sin(t * 2.3 + 1.1).toFloat() * 320_000f
                        val targetU = 420_000f +
                            kotlin.math.cos(t * 0.85).toFloat() * 170_000f +
                            kotlin.math.sin(t * 1.9).toFloat() * 85_000f
                        val prevD = downHistory.lastOrNull() ?: 1_800_000f
                        val prevU = upHistory.lastOrNull() ?: 400_000f
                        nextDown = (prevD * 0.45f + targetD * 0.55f).coerceIn(200_000f, 4_200_000f)
                        nextUp = (prevU * 0.45f + targetU * 0.55f).coerceIn(60_000f, 1_100_000f)
                    }
                } else {
                    nextDown = (downHistory.lastOrNull() ?: 0f) * 0.35f
                    nextUp = (upHistory.lastOrNull() ?: 0f) * 0.35f
                }
                if (downHistory.size >= sampleCount) downHistory.removeAt(0)
                if (upHistory.size >= sampleCount) upHistory.removeAt(0)
                downHistory.add(if (nextDown < 200f) 0f else nextDown)
                upHistory.add(if (nextUp < 200f) 0f else nextUp)
                scrollPhase = nextPhase - 1f
            } else {
                scrollPhase = nextPhase
            }

            // Smoothly ease Y-axis ceiling every frame
            val targetMax = maxOf(
                downHistory.maxOrNull() ?: 0f,
                upHistory.maxOrNull() ?: 0f,
                1024f * 256f
            ) * 1.18f
            smoothMax += (targetMax - smoothMax) * 0.08f
        }
    }

    AdaptiveCard(
        modifier = modifier.height(216.dp),
        insideMargin = PaddingValues(0.dp)
    ) {
        Column(
            modifier = Modifier.fillMaxSize(),
            verticalArrangement = Arrangement.SpaceBetween
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 18.dp, end = 18.dp, top = 18.dp)
            ) {
                Text(
                    text = "实时流量",
                    style = MiuixTheme.textStyles.subtitle,
                    color = MiuixTheme.colorScheme.onBackgroundVariant
                )

                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp)
                        ) {
                            Canvas(Modifier.size(7.dp)) { drawCircle(downColor) }
                            Text(
                                text = "下载",
                                style = MiuixTheme.textStyles.footnote2,
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                            )
                        }
                        Text(
                            text = formatSpeed(displayDown),
                            style = MiuixTheme.textStyles.body1.copy(
                                fontWeight = FontWeight.Bold,
                                fontFeatureSettings = "tnum"
                            ),
                            color = MiuixTheme.colorScheme.onSurfaceContainer,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp)
                        ) {
                            Canvas(Modifier.size(7.dp)) { drawCircle(upColor) }
                            Text(
                                text = "上传",
                                style = MiuixTheme.textStyles.footnote2,
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                            )
                        }
                        Text(
                            text = formatSpeed(displayUp),
                            style = MiuixTheme.textStyles.body1.copy(
                                fontWeight = FontWeight.Bold,
                                fontFeatureSettings = "tnum"
                            ),
                            color = MiuixTheme.colorScheme.onSurfaceContainer,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
            }

            DualTrafficChart(
                downHistory = downHistory,
                upHistory = upHistory,
                scrollPhase = scrollPhase,
                smoothMax = smoothMax,
                downColor = downColor,
                upColor = upColor,
                gridColor = gridColor,
                modifier = Modifier.fillMaxWidth().weight(1f)
            )
        }
    }
}

@Composable
fun OverviewDashboard(app: ClashStore) {
    val s = app.state
    val active = s.running
    val currentNode = s.groups.values.firstOrNull()?.record()?.text("now").orEmpty()
    LaunchedEffect(app.native) {
        if (app.native) app.recheckIpSilently()
    }
    val ipInfo = if (app.native) app.ipSnapshot else remember(active, currentNode) {
        if (active) resolveIpSnapshot(currentNode) else resolveLocalIpSnapshot()
    }
    var uptimeSeconds by remember { mutableLongStateOf(if (app.native) s.uptimeSeconds else if (active) 5076L else 0L) }
    LaunchedEffect(s.uptimeSeconds, app.native) {
        if (app.native) uptimeSeconds = s.uptimeSeconds
    }
    var hideIp by remember { mutableStateOf(false) }
    val sym = MiuixIcons.Symbol
    val isDark = if (app.theme == 0) isSystemInDarkTheme() else app.theme == 2

    val hasCustomBg = LocalHasCustomBg.current
    val translucentHero = hasCustomBg
    val runningGreen = Color(0xFF16A34A)
    val runningCardBg = if (translucentHero) {
        Color.Transparent
    } else {
        if (isDark) Color(0xFF142A1E) else Color(0xFFEAF9F0)
    }
    val idleCardBg = if (translucentHero) {
        Color.Transparent
    } else {
        MiuixTheme.colorScheme.surfaceContainer
    }
    val targetCardBg = if (active) runningCardBg else idleCardBg

    var baseCardBg by remember { mutableStateOf(targetCardBg) }
    var revealCardBg by remember { mutableStateOf(targetCardBg) }
    val revealProgress = remember { Animatable(1f) }
    var initialized by remember { mutableStateOf(false) }
    var prevDark by remember { mutableStateOf(isDark) }
    var prevTranslucent by remember { mutableStateOf(translucentHero) }
    var cardRootPos by remember { mutableStateOf(Offset.Zero) }
    var fabCenterInCard by remember { mutableStateOf<Offset?>(null) }

    LaunchedEffect(active, isDark, translucentHero) {
        if (!initialized || prevDark != isDark || prevTranslucent != translucentHero) {
            initialized = true
            prevDark = isDark
            prevTranslucent = translucentHero
            baseCardBg = targetCardBg
            revealCardBg = targetCardBg
            revealProgress.snapTo(1f)
            return@LaunchedEffect
        }
        baseCardBg = revealCardBg
        revealCardBg = targetCardBg
        revealProgress.snapTo(0f)
        revealProgress.animateTo(1f, tween(durationMillis = 480, easing = FastOutSlowInEasing))
        baseCardBg = revealCardBg
    }

    val fabBg by animateColorAsState(
        if (active) runningGreen else MiuixTheme.colorScheme.primary
    )
    val tagBg = if (active) {
        if (isDark) Color(0xFF1F422E) else Color(0xFFD5F3E1)
    } else {
        MiuixTheme.colorScheme.tertiaryContainer
    }
    val tagFg = if (active) {
        if (isDark) Color(0xFF6EE7B7) else Color(0xFF15803D)
    } else {
        MiuixTheme.colorScheme.onTertiaryContainer
    }

    LaunchedEffect(active) {
        if (!active) {
            uptimeSeconds = 0L
            return@LaunchedEffect
        }
        while (true) {
            delay(1000)
            uptimeSeconds += 1
        }
    }

    val settings = s.settings
    val mobile = isMobile()
    val heroCard: @Composable () -> Unit = {
        AdaptiveCard(
            modifier = Modifier
                .fillMaxWidth()
                .height(if (mobile) 212.dp else 216.dp)
                .onGloballyPositioned { cardRootPos = it.positionInRoot() },
            insideMargin = PaddingValues(0.dp),
            colors = CardDefaults.defaultColors(
                color = if (translucentHero) MiuixTheme.colorScheme.surfaceContainer else baseCardBg
            )
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .drawBehind {
                        drawRect(baseCardBg)
                        val p = revealProgress.value
                        if (p > 0f) {
                            val origin = fabCenterInCard ?: Offset(size.width - 54.dp.toPx(), size.height / 2f)
                            val maxR = maxOf(
                                hypot(origin.x, origin.y),
                                hypot(size.width - origin.x, origin.y),
                                hypot(origin.x, size.height - origin.y),
                                hypot(size.width - origin.x, size.height - origin.y)
                            )
                            drawCircle(
                                color = revealCardBg,
                                radius = maxR * p,
                                center = origin
                            )
                        }
                    }
                    .padding(if (mobile) 16.dp else 20.dp)
            ) {
                if (mobile) {
                    Box(modifier = Modifier.fillMaxSize()) {
                        Column(
                            modifier = Modifier.fillMaxSize(),
                            verticalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text(
                                text = "连接概览",
                                style = MiuixTheme.textStyles.subtitle,
                                color = MiuixTheme.colorScheme.onBackgroundVariant
                            )
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(end = 76.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                CountryFlagIcon(
                                    code = ipInfo.countryCode,
                                    onClick = if (app.native && !app.ipLoading) {
                                        { app.syncIp(force = true) }
                                    } else null
                                )
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(2.dp)
                                    ) {
                                        Text(
                                            text = if (hideIp) "***.***.***.***" else ipInfo.ip,
                                            style = MiuixTheme.textStyles.title4.copy(
                                                fontWeight = FontWeight.Bold,
                                                fontFeatureSettings = "tnum"
                                            ),
                                            color = MiuixTheme.colorScheme.onSurfaceContainer,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f, fill = false)
                                        )
                                        IconButton(
                                            onClick = { hideIp = !hideIp },
                                            minWidth = 28.dp,
                                            minHeight = 28.dp
                                        ) {
                                            Icon(
                                                imageVector = (if (hideIp) sym.Hide else sym.Show).toImageVector(),
                                                contentDescription = if (hideIp) "显示 IP" else "隐藏 IP",
                                                modifier = Modifier.size(16.dp),
                                                tint = MiuixTheme.colorScheme.onSurfaceVariantActions
                                            )
                                        }
                                    }
                                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                        if (ipInfo.ipType.isNotBlank() && ipInfo.purity.isNotBlank()) {
                                            IpTag(ipInfo.ipType, tagBg, tagFg)
                                            IpTag(ipInfo.purity, tagBg, tagFg)
                                        } else if (ipInfo.ip != "检测失败") {
                                            IpTag("检测中", tagBg, tagFg)
                                        }
                                    }
                                }
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(16.dp),
                                verticalAlignment = Alignment.Bottom
                            ) {
                                Column(
                                    modifier = Modifier.width(86.dp),
                                    verticalArrangement = Arrangement.spacedBy(2.dp)
                                ) {
                                    Text(
                                        text = "运行时间",
                                        style = MiuixTheme.textStyles.footnote2,
                                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                                    )
                                    Text(
                                        text = formatUptime(uptimeSeconds),
                                        style = MiuixTheme.textStyles.body1.copy(
                                            fontWeight = FontWeight.Medium,
                                            fontFeatureSettings = "tnum"
                                        ),
                                        color = MiuixTheme.colorScheme.onSurfaceContainer,
                                        maxLines = 1
                                    )
                                }
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(2.dp)
                                ) {
                                    Text(
                                        text = "提供商",
                                        style = MiuixTheme.textStyles.footnote2,
                                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                                    )
                                    Text(
                                        text = ipInfo.provider,
                                        style = MiuixTheme.textStyles.body1.copy(fontWeight = FontWeight.Medium),
                                        color = MiuixTheme.colorScheme.onSurfaceContainer,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                            }
                        }
                        AdaptiveFab(
                            onClick = {
                                if (!app.busy) app.execute(if (active) "stop_kernel" else "start_kernel")
                            },
                            modifier = Modifier
                                .align(Alignment.CenterEnd)
                                .onGloballyPositioned { coords ->
                                    val pos = coords.positionInRoot()
                                    val cx = pos.x - cardRootPos.x + coords.size.width / 2f
                                    val cy = pos.y - cardRootPos.y + coords.size.height / 2f
                                    fabCenterInCard = Offset(cx, cy)
                                },
                            size = 64.dp,
                            containerColor = fabBg
                        ) {
                            Icon(
                                imageVector = (if (active) sym.Pause else sym.Play).toImageVector(),
                                contentDescription = if (active) "暂停运行" else "开始运行",
                                modifier = Modifier.size(28.dp),
                                tint = Color.White
                            )
                        }
                    }
                } else {
                Row(
                    modifier = Modifier.fillMaxSize(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(16.dp)
                ) {
                    Column(
                        modifier = Modifier.weight(1f).fillMaxHeight(),
                        verticalArrangement = Arrangement.SpaceBetween
                    ) {
                        // 左上角卡片标题
                        Text(
                            text = "连接概览",
                            style = MiuixTheme.textStyles.subtitle,
                            color = MiuixTheme.colorScheme.onBackgroundVariant
                        )

                        // 左侧居中：圆形国家图标 + 加粗 IP 地址/小眼睛 + 标签样式 IP 类型与纯净度
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(14.dp)
                        ) {
                            CountryFlagIcon(
                                code = ipInfo.countryCode,
                                onClick = if (app.native && !app.ipLoading) {
                                    { app.syncIp(force = true) }
                                } else null
                            )
                            Column(
                                modifier = Modifier.weight(1f, fill = false),
                                verticalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                                ) {
                                    Text(
                                        text = if (hideIp) "***.***.***.***" else ipInfo.ip,
                                        style = MiuixTheme.textStyles.title3.copy(
                                            fontWeight = FontWeight.Bold,
                                            fontFeatureSettings = "tnum"
                                        ),
                                        color = MiuixTheme.colorScheme.onSurfaceContainer,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f, fill = false)
                                    )
                                    IconButton(
                                        onClick = { hideIp = !hideIp },
                                        minWidth = 28.dp,
                                        minHeight = 28.dp
                                    ) {
                                        Icon(
                                            imageVector = (if (hideIp) sym.Hide else sym.Show).toImageVector(),
                                            contentDescription = if (hideIp) "显示 IP" else "隐藏 IP",
                                            modifier = Modifier.size(16.dp),
                                            tint = MiuixTheme.colorScheme.onSurfaceVariantActions
                                        )
                                    }
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    if (ipInfo.ipType.isNotBlank() && ipInfo.purity.isNotBlank()) {
                                        IpTag(ipInfo.ipType, tagBg, tagFg)
                                        IpTag(ipInfo.purity, tagBg, tagFg)
                                    } else if (ipInfo.ip != "检测失败") {
                                        IpTag("检测中", tagBg, tagFg)
                                    }
                                }
                            }
                        }

                        // 左下角：带标题的运行时间与提供商（内容字体放大）
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(24.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Column(
                                modifier = Modifier.width(96.dp),
                                verticalArrangement = Arrangement.spacedBy(2.dp)
                            ) {
                                Text(
                                    text = "运行时间",
                                    style = MiuixTheme.textStyles.footnote2,
                                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                                )
                                Text(
                                    text = formatUptime(uptimeSeconds),
                                    style = MiuixTheme.textStyles.body1.copy(
                                        fontWeight = FontWeight.Medium,
                                        fontFeatureSettings = "tnum"
                                    ),
                                    color = MiuixTheme.colorScheme.onSurfaceContainer,
                                    maxLines = 1
                                )
                            }
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp)
                            ) {
                                Text(
                                    text = "提供商",
                                    style = MiuixTheme.textStyles.footnote2,
                                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                                )
                                Text(
                                    text = ipInfo.provider,
                                    style = MiuixTheme.textStyles.body1.copy(fontWeight = FontWeight.Medium),
                                    color = MiuixTheme.colorScheme.onSurfaceContainer,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                        }
                    }

                    // 右侧居中：放大版官方 FloatingActionButton（独立控制连接运行/暂停，与系统代理开关解耦）
                    AdaptiveFab(
                        onClick = {
                            if (!app.busy) app.execute(if (active) "stop_kernel" else "start_kernel")
                        },
                        modifier = Modifier.onGloballyPositioned { coords ->
                            val pos = coords.positionInRoot()
                            val cx = pos.x - cardRootPos.x + coords.size.width / 2f
                            val cy = pos.y - cardRootPos.y + coords.size.height / 2f
                            fabCenterInCard = Offset(cx, cy)
                        },
                        size = 68.dp,
                        containerColor = fabBg
                    ) {
                        Icon(
                            imageVector = (if (active) sym.Pause else sym.Play).toImageVector(),
                            contentDescription = if (active) "暂停运行" else "开始运行",
                            modifier = Modifier.size(28.dp),
                            tint = Color.White
                        )
                    }
                }
                }
            }
        }
    }

    val modeAndProxyCard: @Composable () -> Unit = {
        // 连接概览下方同宽卡片：模式切换 + 同行系统代理/虚拟网卡开关（手机端仅展示模式切换）
        AdaptiveCard(
            modifier = Modifier.fillMaxWidth().then(if (mobile) Modifier else Modifier.height(128.dp)),
            insideMargin = PaddingValues(16.dp)
        ) {
            Column(
                modifier = Modifier.fillMaxWidth().then(if (mobile) Modifier else Modifier.fillMaxHeight()),
                verticalArrangement = Arrangement.SpaceBetween
            ) {
                AdaptiveTabRow(
                    tabs = listOf("规则", "全局", "直连"),
                    selectedTabIndex = modes.indexOf(settings.text("mode")).coerceAtLeast(0),
                    onTabSelected = { app.execute("set_mode", obj("mode" to JsonPrimitive(modes[it]))) },
                    maxWidth = if (mobile) 400.dp else 240.dp,
                    modifier = Modifier.fillMaxWidth()
                )
                if (!mobile) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(24.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Row(
                        modifier = Modifier.weight(1f),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "系统代理",
                            style = MiuixTheme.textStyles.body1,
                            color = MiuixTheme.colorScheme.onSurfaceContainer
                        )
                        Switch(
                            checked = settings.flag("systemProxy"),
                            onCheckedChange = { app.patch("systemProxy", JsonPrimitive(it)) },
                            enabled = !app.busy
                        )
                    }
                    Row(
                        modifier = Modifier.weight(1f),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "虚拟网卡",
                            style = MiuixTheme.textStyles.body1,
                            color = MiuixTheme.colorScheme.onSurfaceContainer
                        )
                        Switch(
                            checked = settings.flag("tun"),
                            onCheckedChange = { app.patch("tun", JsonPrimitive(it)) },
                            enabled = !app.busy && !s.starting
                        )
                    }
                }
                }
            }
        }
    }

    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val compact = isMobile() || maxWidth < 680.dp
        if (compact) {
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                heroCard()
                TrafficCard(
                    app = app,
                    active = active,
                    modifier = Modifier.fillMaxWidth()
                )
                modeAndProxyCard()
                SubscriptionCard(
                    app = app,
                    modifier = Modifier.fillMaxWidth()
                )
                NodeSelectCard(
                    app = app,
                    modifier = Modifier.fillMaxWidth()
                )
                if (!mobile) {
                    MemoryCard(
                        app = app,
                        active = active,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
                ActivityMonitorCard(
                    app = app,
                    active = active,
                    currentNode = currentNode,
                    cardHeight = 320.dp,
                    modifier = Modifier.fillMaxWidth()
                )
            }
        } else {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.Top
            ) {
                Column(
                    modifier = Modifier.weight(3f),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    heroCard()
                    modeAndProxyCard()
                    // 左下角剩余空间大卡片：实时连接 / 最近请求 / DNS 查询（三标签切换）
                    ActivityMonitorCard(
                        app = app,
                        active = active,
                        currentNode = currentNode,
                        modifier = Modifier.fillMaxWidth()
                    )
                }

                Column(
                    modifier = Modifier.weight(2f),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    TrafficCard(
                        app = app,
                        active = active,
                        modifier = Modifier.fillMaxWidth()
                    )
                    SubscriptionCard(
                        app = app,
                        modifier = Modifier.fillMaxWidth()
                    )
                    NodeSelectCard(
                        app = app,
                        modifier = Modifier.fillMaxWidth()
                    )
                    MemoryCard(
                        app = app,
                        active = active,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            }
        }
    }
}

private data class ActivityRow(
    val id: String = "",
    val title: String,
    val subtitle: String,
    val rightTop: String,
    val rightBottom: String,
    val badgeColor: Color? = null,
)

@OptIn(ExperimentalScrollBarApi::class)
@Composable
private fun ActivityMonitorCard(
    app: ClashStore,
    active: Boolean,
    currentNode: String,
    cardHeight: Dp = 252.dp,
    modifier: Modifier = Modifier,
) {
    var selectedTab by remember { mutableIntStateOf(0) }
    val nodeLabel = currentNode.ifBlank { "PROXY" }
    val liveConnections = remember { mutableStateListOf<JsonObject>() }
    val recentRequests = remember { mutableStateListOf<ActivityRow>() }
    val recentSeenIds = remember { mutableStateListOf<String>() }
    val dnsRecords = remember { mutableStateListOf<ActivityRow>() }
    var closingConnId by remember { mutableStateOf<String?>(null) }

    // Poll real active connections and accumulate distinct recent requests in native mode
    LaunchedEffect(active, app.native) {
        if (!app.native) return@LaunchedEffect
        if (!active) {
            liveConnections.clear()
            return@LaunchedEffect
        }
        while (true) {
            runCatching {
                val res = invoke("connections").record()
                val conns = res.rows("connections")
                liveConnections.clear()
                liveConnections.addAll(conns)
                conns.forEach { conn ->
                    val cid = conn.text("id")
                    if (cid.isNotBlank() && cid !in recentSeenIds) {
                        recentSeenIds.add(0, cid)
                        val meta = conn["metadata"].record()
                        val host = meta.text("host").ifBlank { meta.text("destinationIP") }
                        val port = meta.text("destinationPort")
                        val rule = conn.text("rule").ifBlank { "MATCH" }
                        val chain = conn["chains"].array().firstOrNull()?.str() ?: nodeLabel
                        val dl = formatTraffic(conn.num("download"))
                        val ul = formatTraffic(conn.num("upload"))
                        recentRequests.add(
                            0,
                            ActivityRow(
                                id = cid,
                                title = if (port.isNotBlank()) "$host:$port" else host,
                                subtitle = "$rule · $chain",
                                rightTop = "↓ $dl",
                                rightBottom = "↑ $ul",
                                badgeColor = Color(0xFF16A34A)
                            )
                        )
                        while (recentRequests.size > 60) recentRequests.removeAt(recentRequests.lastIndex)
                        while (recentSeenIds.size > 120) recentSeenIds.removeAt(recentSeenIds.lastIndex)
                    }
                }
            }
            delay(1500)
        }
    }

    // Stream real DNS query logs when the DNS tab is open in native mode
    LaunchedEffect(selectedTab, active, app.native) {
        if (!app.native || !active || selectedTab != 2) return@LaunchedEffect
        while (true) {
            runCatching {
                val items = invoke(
                    "read_logs",
                    obj("owner" to JsonPrimitive("overview-dns"), "dns" to JsonPrimitive(true))
                ).array().filterIsInstance<JsonObject>()
                items.forEach { item ->
                    val domain = item.text("message")
                    val qType = item.text("level").ifBlank { "A" }
                    val answer = item.text("answer").ifBlank { "查询中..." }
                    val ts = item.num("time")
                    dnsRecords.add(
                        0,
                        ActivityRow(
                            title = domain,
                            subtitle = answer,
                            rightTop = qType,
                            rightBottom = formatRelativeTime(ts),
                            badgeColor = Color(0xFF3482FF)
                        )
                    )
                    while (dnsRecords.size > 80) dnsRecords.removeAt(dnsRecords.lastIndex)
                }
            }
            delay(1500)
        }
    }

    DisposableEffect(app.native) {
        onDispose {
            if (app.native) {
                runCatching {
                    // Best-effort release handled asynchronously on store scope via execute
                }
            }
        }
    }
    LaunchedEffect(selectedTab, active) {
        if (app.native && (selectedTab != 2 || !active)) {
            runCatching { invoke("release_logs", obj("owner" to JsonPrimitive("overview-dns"))) }
        }
    }

    val rows: List<ActivityRow> = remember(
        selectedTab, active, nodeLabel, app.native,
        liveConnections.size, recentRequests.size, dnsRecords.size,
        app.state.connections
    ) {
        when (selectedTab) {
            0 -> {
                if (!active) emptyList()
                else if (app.native) {
                    liveConnections.take(40).map { conn ->
                        val meta = conn["metadata"].record()
                        val host = meta.text("host").ifBlank { meta.text("destinationIP") }
                        val port = meta.text("destinationPort")
                        val net = meta.text("network").uppercase().ifBlank { "TCP" }
                        val rule = conn.text("rule").ifBlank { "MATCH" }
                        val chain = conn["chains"].array().firstOrNull()?.str() ?: nodeLabel
                        val dl = formatTraffic(conn.num("download"))
                        val ul = formatTraffic(conn.num("upload"))
                        ActivityRow(
                            id = conn.text("id"),
                            title = if (port.isNotBlank()) "$host:$port" else host,
                            subtitle = "$net · $rule · $chain",
                            rightTop = "↓ $dl  ↑ $ul",
                            rightBottom = "活跃"
                        )
                    }
                } else {
                    listOf(
                        ActivityRow(title = "api.github.com:443", subtitle = "TCP · DOMAIN-SUFFIX · $nodeLabel", rightTop = "↓ 14.2 MB  ↑ 1.6 MB", rightBottom = "04:18"),
                        ActivityRow(title = "chat.openai.com:443", subtitle = "TCP · DOMAIN-SUFFIX · $nodeLabel", rightTop = "↓ 8.7 MB  ↑ 642 KB", rightBottom = "02:45"),
                        ActivityRow(title = "r3---sn-ogueln7k.googlevideo.com:443", subtitle = "UDP · GEOSITE · $nodeLabel", rightTop = "↓ 64.5 MB  ↑ 1.1 MB", rightBottom = "01:32"),
                        ActivityRow(title = "api.telegram.org:443", subtitle = "TCP · IP-CIDR · $nodeLabel", rightTop = "↓ 2.3 MB  ↑ 418 KB", rightBottom = "00:54"),
                        ActivityRow(title = "upos-sz-mirrorcos.bilivideo.com:443", subtitle = "TCP · DOMAIN-SUFFIX · DIRECT", rightTop = "↓ 31.8 MB  ↑ 520 KB", rightBottom = "00:29"),
                    )
                }
            }
            1 -> {
                if (app.native) recentRequests.toList()
                else if (!active) emptyList()
                else listOf(
                    ActivityRow(title = "api.github.com/repos/compose-miuix-ui/miuix", subtitle = "DOMAIN-SUFFIX · $nodeLabel", rightTop = "42 ms", rightBottom = "刚刚", badgeColor = Color(0xFF16A34A)),
                    ActivityRow(title = "chat.openai.com/backend-api/conversation", subtitle = "AIs · $nodeLabel", rightTop = "68 ms", rightBottom = "3 秒前", badgeColor = Color(0xFF16A34A)),
                    ActivityRow(title = "www.netflix.com/api/shakti/v1/pathEvaluator", subtitle = "Netflix · $nodeLabel", rightTop = "112 ms", rightBottom = "12 秒前", badgeColor = Color(0xFF16A34A)),
                    ActivityRow(title = "api.bilibili.com/x/web-interface/nav", subtitle = "Bilibili · DIRECT", rightTop = "19 ms", rightBottom = "24 秒前", badgeColor = Color(0xFF16A34A)),
                    ActivityRow(title = "store.steampowered.com/api/featured", subtitle = "Steam · DIRECT", rightTop = "31 ms", rightBottom = "41 秒前", badgeColor = Color(0xFF16A34A)),
                )
            }
            else -> {
                if (app.native) dnsRecords.toList()
                else if (!active) emptyList()
                else listOf(
                    ActivityRow(title = "api.github.com", subtitle = "198.18.0.42 (FakeIP)", rightTop = "A", rightBottom = "4 ms", badgeColor = Color(0xFF3482FF)),
                    ActivityRow(title = "chat.openai.com", subtitle = "198.18.0.51 (FakeIP)", rightTop = "HTTPS", rightBottom = "6 ms", badgeColor = Color(0xFF3482FF)),
                    ActivityRow(title = "www.netflix.com", subtitle = "198.18.0.63 (FakeIP)", rightTop = "A", rightBottom = "5 ms", badgeColor = Color(0xFF3482FF)),
                    ActivityRow(title = "api.bilibili.com", subtitle = "119.29.29.29 → 203.107.63.154", rightTop = "A", rightBottom = "14 ms", badgeColor = Color(0xFF3482FF)),
                    ActivityRow(title = "cdn.jsdelivr.net", subtitle = "198.18.0.78 (FakeIP)", rightTop = "AAAA", rightBottom = "8 ms", badgeColor = Color(0xFF3482FF)),
                )
            }
        }
    }

    AdaptiveCard(
        modifier = modifier.height(cardHeight),
        insideMargin = PaddingValues(16.dp)
    ) {
        Column(modifier = Modifier.fillMaxSize()) {
            AdaptiveTabRow(
                tabs = listOf("实时连接", "最近请求", "DNS 查询"),
                selectedTabIndex = selectedTab,
                onTabSelected = { selectedTab = it },
                maxWidth = 240.dp,
                modifier = Modifier.fillMaxWidth()
            )
            Spacer(Modifier.height(10.dp))
            if (rows.isEmpty()) {
                Box(
                    modifier = Modifier.fillMaxWidth().weight(1f),
                    contentAlignment = Alignment.Center
                ) {
                    Text(
                        text = when (selectedTab) {
                            0 -> "暂无实时连接"
                            1 -> "暂无最近请求"
                            else -> "暂无 DNS 查询记录"
                        },
                        style = MiuixTheme.textStyles.body2,
                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                    )
                }
            } else {
                val activityScrollState = rememberScrollState()
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f)
                        .then(if (!isMobile()) Modifier.verticalScrollBar(activityScrollState) else Modifier)
                        .verticalScroll(activityScrollState),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    rows.forEach { row ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .then(
                                    if (app.native && selectedTab == 0 && row.id.isNotBlank()) {
                                        Modifier.clickable { closingConnId = row.id }
                                    } else Modifier
                                ),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Column(
                                modifier = Modifier.weight(1f).padding(end = 12.dp),
                                verticalArrangement = Arrangement.spacedBy(2.dp)
                            ) {
                                Text(
                                    text = row.title,
                                    style = MiuixTheme.textStyles.body2.copy(fontWeight = FontWeight.Medium),
                                    color = MiuixTheme.colorScheme.onSurfaceContainer,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                                Text(
                                    text = row.subtitle,
                                    style = MiuixTheme.textStyles.footnote2,
                                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                            Column(
                                horizontalAlignment = Alignment.End,
                                verticalArrangement = Arrangement.spacedBy(2.dp)
                            ) {
                                Text(
                                    text = row.rightTop,
                                    style = MiuixTheme.textStyles.footnote2.copy(
                                        fontWeight = FontWeight.Medium,
                                        fontFeatureSettings = "tnum"
                                    ),
                                    color = row.badgeColor ?: MiuixTheme.colorScheme.onSurfaceSecondary,
                                    maxLines = 1
                                )
                                Text(
                                    text = row.rightBottom,
                                    style = MiuixTheme.textStyles.footnote2.copy(fontFeatureSettings = "tnum"),
                                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                    maxLines = 1
                                )
                            }
                        }
                    }
                }
            }
        }
    }
    WindowDialog(
        show = closingConnId != null,
        title = "关闭连接？",
        summary = "确认断开这条实时连接",
        onDismissRequest = { closingConnId = null }
    ) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            TextButton("取消", { closingConnId = null }, Modifier.weight(1f))
            TextButton("关闭", {
                val cid = closingConnId
                closingConnId = null
                if (!cid.isNullOrBlank()) {
                    liveConnections.removeAll { it.text("id") == cid }
                    app.execute("close_connection", obj("id" to JsonPrimitive(cid)))
                }
            }, Modifier.weight(1f))
        }
    }
}

private fun resolveNodeDelay(app: ClashStore, node: String): String? {
    val cached = app.delays[node]
    if (!cached.isNullOrBlank()) return cached
    val hist = app.state.proxies[node].record().rows("history").lastOrNull()?.text("delay")
    return hist?.takeIf { it.isNotBlank() }?.let { if (it == "0") "超时" else "$it ms" }
}

private fun formatMemoryMb(mb: Double): String {
    val rounded = (mb * 10.0).roundToInt() / 10.0
    return "$rounded MB"
}

@Composable
private fun NodeSelectCard(app: ClashStore, modifier: Modifier = Modifier) {
    val s = app.state
    val primaryEntry = s.groups.entries.firstOrNull()
    val groupName = primaryEntry?.key.orEmpty()
    val info = primaryEntry?.value?.record()
    val choices = info?.get("all").array().map { it.str() }
    val currentNode = info?.text("now").orEmpty()
    var showMenu by remember { mutableStateOf(false) }

    AdaptiveCard(
        modifier = modifier.height(120.dp),
        insideMargin = PaddingValues(16.dp)
    ) {
        if (primaryEntry == null || choices.isEmpty()) {
            Box(
                modifier = Modifier.fillMaxSize(),
                contentAlignment = Alignment.Center
            ) {
                Text(
                    text = "暂无可选节点",
                    style = MiuixTheme.textStyles.body2,
                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                )
            }
        } else {
            Column(modifier = Modifier.fillMaxSize()) {
                Text(
                    text = "节点选择",
                    style = MiuixTheme.textStyles.subtitle,
                    color = MiuixTheme.colorScheme.onBackgroundVariant
                )

                Box(
                    modifier = Modifier.fillMaxWidth().weight(1f),
                    contentAlignment = Alignment.CenterStart
                ) {
                    Box {
                        var nodeRowWinPos by remember { mutableStateOf(Offset.Zero) }
                        var nodeClickLocal by remember { mutableStateOf(Offset.Zero) }
                        var nodeClickBounds by remember { mutableStateOf(Rect.Zero) }
                        Row(
                            modifier = Modifier
                                .onGloballyPositioned { nodeRowWinPos = it.positionInWindow() }
                                .clip(RoundedCornerShape(8.dp))
                                .pointerInput(Unit) {
                                    detectTapGestures { offset ->
                                        nodeClickLocal = offset
                                        nodeClickBounds = Rect(nodeRowWinPos + offset, Size(1f, 1f))
                                        showMenu = true
                                    }
                                }
                                .padding(vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            Text(
                                text = currentNode.ifBlank { "未选择节点" },
                                style = MiuixTheme.textStyles.body1.copy(fontWeight = FontWeight.SemiBold),
                                color = MiuixTheme.colorScheme.onSurfaceContainer,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false)
                            )
                            DropdownArrowEndAction(
                                actionColor = MiuixTheme.colorScheme.onSurfaceVariantActions
                            )
                        }
                        Box(
                            modifier = Modifier
                                .offset { IntOffset(nodeClickLocal.x.roundToInt(), nodeClickLocal.y.roundToInt()) }
                                .size(1.dp)
                        ) {
                            AdaptiveCascadingListPopup(
                                show = showMenu,
                                alignment = PopupPositionProvider.Align.Start,
                                anchorBounds = nodeClickBounds,
                                onDismissRequest = { showMenu = false },
                                maxHeight = 320.dp,
                                entries = listOf(
                                    DropdownEntry(
                                        items = choices.map { node ->
                                            val isCurrent = node == currentNode
                                            DropdownItem(
                                                text = node,
                                                selected = isCurrent,
                                                onClick = {
                                                    showMenu = false
                                                    if (!isCurrent && !app.busy) {
                                                        app.execute(
                                                            "select_proxy",
                                                            obj(
                                                                "group" to JsonPrimitive(groupName),
                                                                "name" to JsonPrimitive(node)
                                                            )
                                                        )
                                                    }
                                                }
                                            )
                                        }
                                    )
                                )
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MemoryCard(app: ClashStore, active: Boolean, modifier: Modifier = Modifier) {
    var appMemMb by remember(app.native) { mutableDoubleStateOf(if (app.native) 0.0 else 68.4) }
    var coreMemMb by remember(app.native) { mutableDoubleStateOf(if (app.native) 0.0 else if (active) 42.6 else 18.2) }
    var tick by remember { mutableIntStateOf(0) }

    LaunchedEffect(active, app.native) {
        while (true) {
            if (app.native) {
                runCatching {
                    val m = invoke("memory_usage").record()
                    appMemMb = (m["appBytes"]?.jsonPrimitive?.doubleOrNull ?: 0.0) / (1024.0 * 1024.0)
                    coreMemMb = (m["coreBytes"]?.jsonPrimitive?.doubleOrNull ?: 0.0) / (1024.0 * 1024.0)
                }
            } else {
                tick++
                val wave = kotlin.math.sin(tick * 0.65)
                val wave2 = kotlin.math.cos(tick * 0.48)
                appMemMb = (if (active) 68.4 else 64.2) + wave * 1.8
                coreMemMb = (if (active) 42.6 else 18.2) + wave2 * (if (active) 2.4 else 0.6)
            }
            delay(2000)
        }
    }

    val appDotColor = Color(0xFF3482FF)
    val coreDotColor = Color(0xFF16A34A)

    AdaptiveCard(
        modifier = modifier.height(120.dp),
        insideMargin = PaddingValues(16.dp)
    ) {
        Column(
            modifier = Modifier.fillMaxSize(),
            verticalArrangement = Arrangement.SpaceBetween
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "内存占用",
                    style = MiuixTheme.textStyles.subtitle,
                    color = MiuixTheme.colorScheme.onBackgroundVariant
                )
                Text(
                    text = "总计 ${formatMemoryMb(appMemMb + coreMemMb)}",
                    style = MiuixTheme.textStyles.footnote2.copy(fontFeatureSettings = "tnum"),
                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                    maxLines = 1
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(16.dp),
                verticalAlignment = Alignment.Bottom
            ) {
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp)
                    ) {
                        Canvas(Modifier.size(7.dp)) { drawCircle(appDotColor) }
                        Text(
                            text = "软件",
                            style = MiuixTheme.textStyles.footnote2,
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                        )
                    }
                    Text(
                        text = formatMemoryMb(appMemMb),
                        style = MiuixTheme.textStyles.headline2.copy(
                            fontWeight = FontWeight.Bold,
                            fontFeatureSettings = "tnum"
                        ),
                        color = MiuixTheme.colorScheme.onSurfaceContainer,
                        maxLines = 1
                    )
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp)
                    ) {
                        Canvas(Modifier.size(7.dp)) { drawCircle(coreDotColor) }
                        Text(
                            text = "内核",
                            style = MiuixTheme.textStyles.footnote2,
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                        )
                    }
                    Text(
                        text = formatMemoryMb(coreMemMb),
                        style = MiuixTheme.textStyles.headline2.copy(
                            fontWeight = FontWeight.Bold,
                            fontFeatureSettings = "tnum"
                        ),
                        color = MiuixTheme.colorScheme.onSurfaceContainer,
                        maxLines = 1
                    )
                }
            }
        }
    }
}

@Composable
private fun SubscriptionCard(app: ClashStore, modifier: Modifier = Modifier) {
    val s = app.state
    val profiles = s.profiles
    val profile = s.current
    var showSwitchMenu by remember { mutableStateOf(false) }
    var subCardWinPos by remember { mutableStateOf(Offset.Zero) }
    var subClickLocal by remember { mutableStateOf(Offset.Zero) }
    var subClickBounds by remember { mutableStateOf(Rect.Zero) }

    Box(modifier = modifier) {
        AdaptiveCard(
            modifier = Modifier
                .fillMaxWidth()
                .height(128.dp)
                .onGloballyPositioned { subCardWinPos = it.positionInWindow() }
                .pointerInput(profiles.isNotEmpty()) {
                    if (profiles.isNotEmpty()) {
                        detectTapGestures { offset ->
                            subClickLocal = offset
                            subClickBounds = Rect(subCardWinPos + offset, Size(1f, 1f))
                            showSwitchMenu = true
                        }
                    }
                },
            insideMargin = PaddingValues(16.dp)
        ) {
            if (profile == null) {
                Box(
                    modifier = Modifier.fillMaxSize(),
                    contentAlignment = Alignment.Center
                ) {
                    Text(
                        text = "暂无订阅",
                        style = MiuixTheme.textStyles.body2,
                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                    )
                }
            } else {
                val used = profile.num("upload") + profile.num("download")
                val total = profile.num("total")
                val remaining = (total - used).coerceAtLeast(0.0)
                val progress = if (total > 0.0) (used / total).toFloat().coerceIn(0f, 1f) else 0f

                Column(
                    modifier = Modifier.fillMaxSize(),
                    verticalArrangement = Arrangement.SpaceBetween
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Row(
                            modifier = Modifier.weight(1f).padding(end = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            Text(
                                text = profile.text("name").ifBlank { "当前订阅" },
                                style = MiuixTheme.textStyles.subtitle,
                                color = MiuixTheme.colorScheme.onSurfaceContainer,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false)
                            )
                            if (app.updatingProfileId == profile.text("id")) {
                                InfiniteProgressIndicator(size = 16.dp)
                            }
                            DropdownArrowEndAction(
                                actionColor = MiuixTheme.colorScheme.onSurfaceVariantActions
                            )
                        }
                        Text(
                            text = formatDate(profile.num("expire")),
                            style = MiuixTheme.textStyles.footnote2.copy(fontFeatureSettings = "tnum"),
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                            maxLines = 1
                        )
                    }

                    LinearProgressIndicator(
                        progress = { progress },
                        modifier = Modifier.fillMaxWidth()
                    )

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = if (total > 0.0) "${formatTraffic(used)} / ${formatTraffic(total)}" else "无流量统计",
                            style = MiuixTheme.textStyles.footnote1.copy(fontFeatureSettings = "tnum"),
                            color = MiuixTheme.colorScheme.onSurfaceSecondary,
                            maxLines = 1
                        )
                        if (total > 0.0) {
                            Text(
                                text = "剩余 ${formatTraffic(remaining)}",
                                style = MiuixTheme.textStyles.footnote1.copy(fontFeatureSettings = "tnum"),
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                maxLines = 1
                            )
                        }
                    }
                }
            }
        }
        Box(
            modifier = Modifier
                .offset { IntOffset(subClickLocal.x.roundToInt(), subClickLocal.y.roundToInt()) }
                .size(1.dp)
        ) {
            AdaptiveCascadingListPopup(
                show = showSwitchMenu,
                alignment = PopupPositionProvider.Align.Start,
                anchorBounds = subClickBounds,
                onDismissRequest = { showSwitchMenu = false },
                entries = listOf(
                    DropdownEntry(
                        items = profiles.map { p ->
                            val id = p.text("id")
                            val isCurrent = id == s.active
                            val pTotal = p.num("total")
                            val pUsed = p.num("upload") + p.num("download")
                            val pRem = (pTotal - pUsed).coerceAtLeast(0.0)
                            DropdownItem(
                                text = p.text("name").ifBlank { "未命名订阅" },
                                summary = if (pTotal > 0.0) {
                                    "剩余 ${formatTraffic(pRem)} · ${formatDate(p.num("expire"))}"
                                } else {
                                    formatDate(p.num("expire"))
                                },
                                selected = isCurrent,
                                onClick = {
                                    showSwitchMenu = false
                                    if (!isCurrent && !app.busy) {
                                        app.switchProfile(id)
                                    }
                                }
                            )
                        }
                    )
                )
            )
        }
    }
}

@Composable
fun Overview(app: ClashStore) {
    val s = app.state
    val settings = s.settings
    SmallTitle("代理控制")
    Card(Modifier.fillMaxWidth()) {
        TabRowWithContour(listOf("规则", "全局", "直连"), modes.indexOf(settings.text("mode")).coerceAtLeast(0),
            { app.execute("set_mode", obj("mode" to JsonPrimitive(modes[it]))) },
            Modifier.fillMaxWidth().padding(12.dp))
        SuperSwitch(settings.flag("systemProxy"), { app.patch("systemProxy", JsonPrimitive(it)) }, "系统代理",
            enabled = !app.busy, summary = if (settings.flag("systemProxy")) "已接管系统 HTTP / SOCKS 流量" else "开启后自动接管系统代理")
        SuperSwitch(settings.flag("tun"), { app.patch("tun", JsonPrimitive(it)) }, "TUN 模式",
            enabled = !app.busy && !s.starting, summary = "虚拟网卡接管全局流量")
        if (s.startupError.isNotBlank()) {
            HorizontalDivider()
            BasicComponent(
                title = "内核异常",
                summary = s.startupError,
                endActions = {
                    TextButton("重试", { app.execute("start_kernel") }, enabled = !app.busy && !s.starting)
                }
            )
        }
    }
}

@Composable
fun Groups(app: ClashStore) {
    val s = app.state
    SmallTitle("当前节点与策略组")
    Card(Modifier.fillMaxWidth()) {
        if (s.groups.isEmpty()) BasicComponent(title = when {
            s.current == null -> "导入配置后可查看策略组"
            else -> "暂无策略组"
        })
        s.groups.forEach { (group, raw) ->
            val info = raw.record()
            val choices = info["all"].array().map { it.str() }
            val now = info.text("now")
            val latency = app.delays[now] ?: s.proxies[now].record().rows("history").lastOrNull()
                ?.text("delay")?.let { if (it == "0") "超时" else "$it ms" } ?: "未测速"
            if (choices.isNotEmpty() && info.text("type") == "Selector") {
                SuperDropdown(items = choices, selectedIndex = choices.indexOf(now).coerceAtLeast(0),
                    title = group, summary = latency, enabled = !app.busy, maxHeight = 360.dp,
                    onSelectedIndexChange = {
                        app.execute("select_proxy", obj("group" to JsonPrimitive(group), "name" to JsonPrimitive(choices[it])))
                    })
            } else BasicComponent(title = group, summary = "$now · $latency")
            if (now.isNotEmpty()) SuperArrow(title = "测试延迟", summary = now, enabled = !app.busy,
                onClick = { app.execute("test_delay", obj("name" to JsonPrimitive(now))) })
        }
    }
}

@Composable
fun AddUrlDialog(app: ClashStore, show: Boolean, onDismiss: () -> Unit) {
    val input = rememberTextFieldState()
    WindowDialog(
        show = show,
        title = "导入订阅链接",
        summary = "请输入 Clash 订阅地址",
        onDismissRequest = onDismiss
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            TextField(
                state = input,
                label = "订阅 URL",
                lineLimits = TextFieldLineLimits.SingleLine,
                modifier = Modifier.fillMaxWidth()
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                TextButton(
                    text = "取消",
                    onClick = onDismiss,
                    modifier = Modifier.weight(1f)
                )
                TextButton(
                    text = "导入",
                    onClick = {
                        app.add(input.text.toString()) {
                            input.edit { replace(0, length, "") }
                            onDismiss()
                        }
                    },
                    modifier = Modifier.weight(1f),
                    enabled = !app.busy && input.text.isNotBlank()
                )
            }
        }
    }
}

private fun JsonObject.num(key: String): Double =
    this[key]?.jsonPrimitive?.doubleOrNull ?: 0.0

private fun formatTraffic(bytes: Double): String {
    if (bytes <= 0.0) return "0 B"
    val units = listOf("B", "KB", "MB", "GB", "TB")
    var v = bytes
    var i = 0
    while (v >= 1024.0 && i < units.lastIndex) {
        v /= 1024.0
        i++
    }
    val rounded = (v * 10.0).roundToInt() / 10.0
    return "$rounded ${units[i]}"
}

@Composable
fun Profiles(app: ClashStore) {
    val s = app.state
    var deleting by remember { mutableStateOf<JsonObject?>(null) }
    var editing by remember { mutableStateOf<JsonObject?>(null) }
    var contextMenuId by remember { mutableStateOf<String?>(null) }
    var contextMenuPos by remember { mutableStateOf(Offset.Zero) }
    val sym = MiuixIcons.Symbol

    SmallTitle("已添加配置")
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        s.profiles.forEach { p ->
            val id = p.text("id")
            val active = id == s.active
            val args = obj("id" to p.getValue("id"))
            val used = p.num("upload") + p.num("download")
            val total = p.num("total")
            val remaining = (total - used).coerceAtLeast(0.0)
            val progress = if (total > 0.0) (used / total).toFloat().coerceIn(0f, 1f) else 0f
            val hasUrl = p.text("url").isNotEmpty()
            val isUpdating = app.updatingProfileId == id

            val mobileCard = isMobile()
            var cardBounds by remember { mutableStateOf(Rect.Zero) }
            Box(Modifier.fillMaxWidth()) {
                AdaptiveCard(
                    modifier = Modifier
                        .fillMaxWidth()
                        .onGloballyPositioned { cardBounds = it.boundsInWindow() }
                        .then(
                            if (mobileCard) {
                                Modifier.pointerInput(id, active, app.busy) {
                                    detectTapGestures(
                                        onTap = {
                                            if (!active && !app.busy) app.switchProfile(id)
                                        },
                                        onLongPress = { pos ->
                                            contextMenuPos = pos
                                            contextMenuId = id
                                        }
                                    )
                                }
                            } else {
                                Modifier.pointerInput(id) {
                                    awaitPointerEventScope {
                                        while (true) {
                                            val event = awaitPointerEvent()
                                            if (event.type == PointerEventType.Press && event.buttons.isSecondaryPressed) {
                                                contextMenuPos = event.changes.firstOrNull()?.position ?: Offset.Zero
                                                contextMenuId = id
                                            }
                                        }
                                    }
                                }
                            }
                        ),
                    insideMargin = PaddingValues(16.dp),
                    onClick = if (mobileCard) null else ({
                        if (!active && !app.busy) app.switchProfile(id)
                    })
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(14.dp)
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = p.text("name"),
                                style = MiuixTheme.textStyles.headline2,
                                color = if (active) MiuixTheme.colorScheme.primary else MiuixTheme.colorScheme.onSurfaceContainer
                            )

                            Spacer(Modifier.height(10.dp))
                            LinearProgressIndicator(
                                progress = { progress },
                                modifier = Modifier.fillMaxWidth()
                            )
                            Spacer(Modifier.height(8.dp))

                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                Text(
                                    text = if (total > 0.0) "已用 ${formatTraffic(used)} · 剩余 ${formatTraffic(remaining)}" else "无流量统计",
                                    style = MiuixTheme.textStyles.footnote1,
                                    color = MiuixTheme.colorScheme.onSurfaceSecondary
                                )
                                if (total > 0.0) {
                                    Text(
                                        text = "共 ${formatTraffic(total)}",
                                        style = MiuixTheme.textStyles.footnote1,
                                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                                    )
                                }
                            }

                            Spacer(Modifier.height(6.dp))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                Text(
                                    text = formatDate(p.num("expire")),
                                    style = MiuixTheme.textStyles.footnote1,
                                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                                )
                                Text(
                                    text = if (isUpdating) "正在更新..." else formatRelativeTime(p.num("updatedAt")),
                                    style = MiuixTheme.textStyles.footnote1,
                                    color = if (isUpdating) MiuixTheme.colorScheme.primary else MiuixTheme.colorScheme.onSurfaceVariantSummary
                                )
                            }
                        }

                        if (isUpdating) {
                            InfiniteProgressIndicator(size = 22.dp)
                        }
                        if (active) {
                            Checkbox(
                                state = ToggleableState.On,
                                onClick = null
                            )
                        }
                    }
                }

                val touchWindowX = cardBounds.left + contextMenuPos.x
                val touchWindowY = cardBounds.top + contextMenuPos.y
                val pressBounds = if (cardBounds != Rect.Zero) {
                    Rect(touchWindowX, touchWindowY, touchWindowX + 1f, touchWindowY + 1f)
                } else Rect.Zero
                val alignEnd = cardBounds.width > 0f && contextMenuPos.x > cardBounds.width * 0.55f
                Box(
                    modifier = Modifier
                        .offset { IntOffset(contextMenuPos.x.roundToInt(), contextMenuPos.y.roundToInt()) }
                        .size(1.dp)
                ) {
                    AdaptiveCascadingListPopup(
                        show = contextMenuId == id,
                        alignment = if (alignEnd) PopupPositionProvider.Align.End else PopupPositionProvider.Align.Start,
                        anchorBounds = pressBounds,
                        onDismissRequest = { contextMenuId = null },
                        entries = listOf(
                            DropdownEntry(
                                items = listOf(
                                    DropdownItem(
                                        text = "编辑",
                                        icon = { m -> Icon(sym.Edit.toImageVector(), null, m.size(18.dp)) },
                                        onClick = {
                                            contextMenuId = null
                                            editing = p
                                        }
                                    ),
                                    DropdownItem(
                                        text = "更新订阅",
                                        enabled = (hasUrl || p.text("pluginId").isNotBlank()) && !app.busy,
                                        icon = { m -> Icon(sym.Refresh.toImageVector(), null, m.size(18.dp)) },
                                        onClick = {
                                            contextMenuId = null
                                            app.updateProfile(id)
                                        }
                                    ),
                                    DropdownItem(
                                        text = "删除",
                                        enabled = !app.busy,
                                        icon = { m -> Icon(sym.Delete.toImageVector(), null, m.size(18.dp)) },
                                        onClick = {
                                            contextMenuId = null
                                            deleting = p
                                        }
                                    ),
                                )
                            )
                        )
                    )
                }
            }
        }
    }

    editing?.let { target ->
        key(target.text("id")) {
            val pluginId = target.text("pluginId")
            if (pluginId.isNotBlank()) {
                val plugin = app.state.plugins.find {
                    it.text("id") == pluginId || it.text("manifestId") == pluginId
                }
                val editDlg = plugin?.get("profileSource")?.record()?.get("editDialog")?.record()
                val title = editDlg?.text("title")?.ifBlank { "编辑配置" } ?: "编辑配置"
                val submitLabel = editDlg?.text("submitLabel")?.ifBlank { "保存" } ?: "保存"
                val fields = editDlg?.rows("fields").orEmpty().ifEmpty {
                    listOf(
                        obj(
                            "key" to JsonPrimitive("name"),
                            "label" to JsonPrimitive("配置名称"),
                            "kind" to JsonPrimitive("text"),
                            "required" to JsonPrimitive(true)
                        )
                    )
                }
                val states = remember(target.text("id")) {
                    fields.associate { f ->
                        val k = f.text("key")
                        val initial = if (k == "name") target.text("name") else f.text("default")
                        k to TextFieldState(initial)
                    }
                }
                val showPwd = remember(target.text("id")) { mutableStateMapOf<String, Boolean>() }
                var error by remember { mutableStateOf<String?>(null) }
                WindowDialog(
                    show = true,
                    title = title,
                    summary = error,
                    onDismissRequest = { editing = null }
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        fields.forEach { field ->
                            val fKey = field.text("key")
                            val label = field.text("label")
                            val isPassword = field.text("kind") == "password"
                            val revealed = showPwd[fKey] == true
                            val tfState = states[fKey] ?: rememberTextFieldState("")
                            val maskTransform = remember {
                                OutputTransformation {
                                    if (length > 0) replace(0, length, "•".repeat(length))
                                }
                            }
                            TextField(
                                state = tfState,
                                label = label,
                                lineLimits = TextFieldLineLimits.SingleLine,
                                outputTransformation = if (isPassword && !revealed) maskTransform else null,
                                trailingIcon = if (isPassword) {
                                    {
                                        IconButton(onClick = { showPwd[fKey] = !revealed }) {
                                            Icon(
                                                imageVector = (if (revealed) sym.Hide else sym.Show).toImageVector(),
                                                contentDescription = if (revealed) "隐藏密码" else "显示密码",
                                                modifier = Modifier.size(18.dp)
                                            )
                                        }
                                    }
                                } else null,
                                modifier = Modifier.fillMaxWidth()
                            )
                        }
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            TextButton("取消", { editing = null }, Modifier.weight(1f), enabled = !app.busy)
                            TextButton(
                                text = submitLabel,
                                enabled = !app.busy,
                                modifier = Modifier.weight(1f),
                                onClick = {
                                    val missing = fields.firstOrNull { f ->
                                        f.flag("required") && states[f.text("key")]?.text?.toString()?.trim().isNullOrEmpty()
                                    }
                                    if (missing != null) {
                                        error = "请填写${missing.text("label")}"
                                        return@TextButton
                                    }
                                    val form = JsonObject(
                                        fields.associate { f ->
                                            val k = f.text("key")
                                            val raw = states[k]?.text?.toString().orEmpty()
                                            k to JsonPrimitive(if (f.text("kind") == "password") raw else raw.trim())
                                        }
                                    )
                                    app.pluginEditProfile(target.text("id"), form) { editing = null }
                                }
                            )
                        }
                    }
                }
            } else {
                val nameState = rememberTextFieldState(target.text("name"))
                val urlState = rememberTextFieldState(target.text("url"))
                WindowDialog(
                    show = true,
                    title = "编辑配置",
                    onDismissRequest = { editing = null }
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        TextField(
                            state = nameState,
                            label = "配置名称",
                            lineLimits = TextFieldLineLimits.SingleLine,
                            modifier = Modifier.fillMaxWidth()
                        )
                        TextField(
                            state = urlState,
                            label = "订阅链接",
                            lineLimits = TextFieldLineLimits.SingleLine,
                            modifier = Modifier.fillMaxWidth()
                        )
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            TextButton("取消", { editing = null }, Modifier.weight(1f))
                            TextButton("保存", {
                                app.execute(
                                    "edit_subscription",
                                    obj(
                                        "id" to target.getValue("id"),
                                        "name" to JsonPrimitive(nameState.text.toString()),
                                        "url" to JsonPrimitive(urlState.text.toString())
                                    )
                                )
                                editing = null
                            }, Modifier.weight(1f), enabled = nameState.text.isNotBlank())
                        }
                    }
                }
            }
        }
    }

    WindowDialog(show = deleting != null, title = "删除配置？", summary = deleting?.text("name"),
        onDismissRequest = { deleting = null }) {
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            TextButton("取消", { deleting = null }, Modifier.weight(1f))
            TextButton("删除", {
                deleting?.let { app.execute("remove_subscription", obj("id" to it.getValue("id"))) }
                deleting = null
            }, Modifier.weight(1f))
        }
    }
}

