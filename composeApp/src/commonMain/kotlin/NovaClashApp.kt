import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.IntOffset
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import kotlinx.coroutines.launch
import top.yukonga.miuix.kmp.utils.PagerNavigationSpringSpec
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import novaclash.resources.Res
import novaclash.resources.app_icon
import org.jetbrains.compose.resources.painterResource
import top.yukonga.miuix.kmp.basic.*
import top.yukonga.miuix.kmp.interfaces.ExperimentalScrollBarApi
import top.yukonga.miuix.kmp.blur.layerBackdrop
import top.yukonga.miuix.kmp.blur.rememberLayerBackdrop
import top.yukonga.miuix.kmp.glass.GlassIconButton
import top.yukonga.miuix.kmp.glass.GlassPopup
import top.yukonga.miuix.kmp.glass.GlassPopupItem
import top.yukonga.miuix.kmp.glass.GlassPopupSizing
import top.yukonga.miuix.kmp.glass.GlassTopAppBar
import top.yukonga.miuix.kmp.glass.GlassTopAppBarDefaults
import top.yukonga.miuix.kmp.glass.glass
import top.yukonga.miuix.kmp.icon.MiuixIcons
import top.yukonga.miuix.kmp.icon.symbol.*
import top.yukonga.miuix.kmp.material.GlassColorBlendMode
import top.yukonga.miuix.kmp.material.GlassColorLayer
import top.yukonga.miuix.kmp.material.GlassDefaults
import top.yukonga.miuix.kmp.material.GlassMaterial
import top.yukonga.miuix.kmp.material.GlassShape
import top.yukonga.miuix.kmp.preference.WindowDropdownPreference
import top.yukonga.miuix.kmp.symbol.toImageVector
import top.yukonga.miuix.kmp.theme.*
import top.yukonga.miuix.kmp.window.WindowDialog

@OptIn(ExperimentalScrollBarApi::class)
@Composable
fun NovaClashApp(
    app: ClashStore,
    textStyles: TextStyles = MiuixTheme.textStyles,
) {
    val settings = app.state.settings
    val dark = if (app.theme == 0) isSystemInDarkTheme() else app.theme == 2
    val palette = if (dark) darkColorScheme() else lightColorScheme()
    val accent = when (settings.text("themeColor")) {
        "蓝色" -> if (dark) Color(0xFF86B6FF) else Color(0xFF175DC8)
        "绿色" -> if (dark) Color(0xFF64D5A1) else Color(0xFF08754D)
        "紫色" -> if (dark) Color(0xFFC4A5FF) else Color(0xFF7143BF)
        "橙色" -> if (dark) Color(0xFFFFB36B) else Color(0xFFAA4900)
        else -> palette.primary
    }
    val colors = rememberAnimatedMiuixColors(palette.copy(primary = accent))
    val glassLevel = resolveGlassLevel(settings.text("liquidGlass"))
    val rootBackdrop = rememberLayerBackdrop()
    val popupHost = remember { GlassPopupHostState() }
    val bgBitmap = remember(app.bgImageBase64) { decodeBase64Image(app.bgImageBase64) }

    MiuixTheme(colors = colors, textStyles = textStyles) {
        Box(Modifier.fillMaxSize()) {
            Box(
                modifier = Modifier
                    .matchParentSize()
                    .layerBackdrop(rootBackdrop)
                    .background(MiuixTheme.colorScheme.surface)
            ) {
                if (bgBitmap != null) {
                    Image(
                        bitmap = bgBitmap,
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        alpha = app.bgOpacity,
                        modifier = Modifier
                            .fillMaxSize()
                            .then(if (app.bgBlur > 0.5f) Modifier.blur(app.bgBlur.dp) else Modifier)
                    )
                }
            }
            CompositionLocalProvider(
                LocalGlassLevel provides glassLevel,
                LocalGlassBackdrop provides rootBackdrop,
                LocalIsDarkTheme provides dark,
                LocalGlassPopupHost provides popupHost,
                LocalHasCustomBg provides (bgBitmap != null),
                LocalCardOpacity provides app.cardOpacity,
                LocalCardBlur provides app.cardBlur
            ) {
                NovaClash(app, hasCustomBg = bgBitmap != null, bgBitmap = bgBitmap)
            }
            val req = popupHost.request
            if (req != null) {
                GlassPopup(
                    show = popupHost.show,
                    onDismissRequest = {
                        popupHost.show = false
                        req.onDismissRequest()
                    },
                    anchorBounds = req.anchorBounds,
                    backdrop = rootBackdrop,
                    secondary = req.secondary,
                    horizontalAlignment = req.horizontalAlignment,
                    sizing = if (req.maxHeight != null) GlassPopupSizing(maxHeight = req.maxHeight) else GlassPopupSizing()
                ) {
                    req.entries.forEachIndexed { entryIdx, entry ->
                        if (entryIdx > 0) HorizontalDivider()
                        entry.items.forEach { item ->
                            GlassPopupItem(
                                text = item.text,
                                summary = item.summary,
                                selected = item.selected,
                                enabled = entry.enabled && item.enabled,
                                onClick = {
                                    popupHost.show = false
                                    item.onClick?.invoke()
                                }
                            )
                        }
                    }
                }
            }
        }
    }
}

private val pages = listOf("概览", "代理", "配置", "规则", "插件", "设置")
private val symbols = MiuixIcons.Symbol

@Composable
private fun RailMenuItem(
    selected: Boolean,
    onClick: () -> Unit,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
) {
    val glassLevel = LocalGlassLevel.current
    val selectedColor = when (glassLevel) {
        GlassLevel.Standard, GlassLevel.Ultra -> MiuixTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.85f)
        GlassLevel.Off -> MiuixTheme.colorScheme.surfaceContainerHigh
    }
    Card(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 2.dp),
        cornerRadius = 10.dp,
        colors = CardDefaults.defaultColors(
            color = if (selected) selectedColor else Color.Transparent
        ),
        onClick = onClick
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().height(38.dp).padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                modifier = Modifier.size(19.dp),
                tint = if (selected) MiuixTheme.colorScheme.primary else MiuixTheme.colorScheme.onSurfaceContainer
            )
            Text(
                text = label,
                style = MiuixTheme.textStyles.body2,
                color = if (selected) MiuixTheme.colorScheme.primary else MiuixTheme.colorScheme.onSurfaceContainer
            )
        }
    }
}

@Composable
private fun PageBackgroundLayer(
    bgBitmap: ImageBitmap?,
    opacity: Float,
    blur: Float,
) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(MiuixTheme.colorScheme.surface)
    ) {
        if (bgBitmap != null) {
            Image(
                bitmap = bgBitmap,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                alpha = opacity,
                modifier = Modifier
                    .fillMaxSize()
                    .then(if (blur > 0.5f) Modifier.blur(blur.dp) else Modifier)
            )
        }
    }
}

@Composable
private fun NovaClash(app: ClashStore, hasCustomBg: Boolean = false, bgBitmap: ImageBitmap? = null) {
    var page by remember { mutableIntStateOf(0) }
    var settingsStack by remember { mutableStateOf(emptyList<String>()) }
    var addMenuOpen by remember { mutableStateOf(false) }
    var urlDialogOpen by remember { mutableStateOf(false) }
    var activeLoginPlugin by remember { mutableStateOf<JsonObject?>(null) }
    val icons = remember {
        listOf(symbols.GridView, symbols.Link, symbols.Folder, symbols.Document, symbols.Widget, symbols.Settings)
            .map { it.toImageVector() }
    }
    LaunchedEffect(Unit) { app.refresh() }
    LaunchedEffect(app.native) {
        if (!app.native) return@LaunchedEffect
        while (true) {
            delay(2500)
            app.pollCoreStatus()
        }
    }
    LaunchedEffect(app.state.starting) {
        while (app.state.starting) { delay(1000); app.refresh() }
    }
    val rootBackdrop = LocalGlassBackdrop.current
    val isDark = LocalIsDarkTheme.current
    val pageAnim = app.state.settings.text("tabAnimation").ifBlank { "淡入" }
    val selectPage: (Int) -> Unit = { idx ->
        page = idx
        if (idx != 5) settingsStack = emptyList()
    }
    val mobile = isMobile()
    val macDesktop = app.desktop && isMacOS()
    PlatformBackHandler(enabled = settingsStack.isNotEmpty() || (mobile && page != 0)) {
        if (settingsStack.isNotEmpty()) {
            settingsStack = settingsStack.dropLast(1)
        } else if (mobile && page != 0) {
            selectPage(0)
        }
    }
    val mobileTabs = remember(icons) {
        listOf(
            Triple(0, "概览", icons[0]),
            Triple(1, "代理", icons[1]),
            Triple(2, "配置", icons[2]),
            Triple(5, "更多", icons[5]),
        )
    }
    val navItems = remember(mobileTabs) { mobileTabs.map { it.second to it.third } }
    val kernelStatusColor = when {
        app.state.starting || (app.native && !app.coreCheckedOnce) -> Color(0xFFF59E0B)
        !app.native || app.state.coreRunning -> Color(0xFF16A34A)
        else -> Color(0xFFE94634)
    }
    val kernelStatusText = when {
        app.state.starting || (app.native && !app.coreCheckedOnce) -> "内核连接中"
        !app.native || app.state.coreRunning -> "内核已连接"
        else -> "内核未连接"
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = !mobile && maxWidth >= 840.dp
        val height = maxHeight
        Row(Modifier.fillMaxSize()) {
            if (wide) {
                val railHeader: @Composable () -> Unit = {
                    val headerDragMod = if (!macDesktop) Modifier else Modifier.pointerInput(Unit) {
                        detectDragGestures(onDragStart = { app.window("start_dragging") }) { _, _ -> }
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .then(headerDragMod)
                            .padding(
                                start = 18.dp,
                                end = 12.dp,
                                top = if (macDesktop) 42.dp else 8.dp,
                                bottom = 8.dp
                            ),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Image(
                            painter = painterResource(Res.drawable.app_icon),
                            contentDescription = "NovaClash",
                            modifier = Modifier.size(34.dp)
                        )
                        Text(
                            text = "NovaClash",
                            style = MiuixTheme.textStyles.title3.copy(fontWeight = FontWeight.Bold),
                            color = MiuixTheme.colorScheme.onSurface
                        )
                    }
                }
                val railFooter: @Composable () -> Unit = {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 20.dp, end = 12.dp, top = 8.dp, bottom = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(kernelStatusColor)
                        )
                        Text(
                            text = kernelStatusText,
                            style = MiuixTheme.textStyles.footnote1,
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                        )
                    }
                }
                val railContent: @Composable () -> Unit = {
                    Column(
                        modifier = Modifier.heightIn(min = (height - if (macDesktop) 134.dp else 100.dp).coerceAtLeast(0.dp)),
                        verticalArrangement = Arrangement.SpaceBetween
                    ) {
                        Column {
                            pages.forEachIndexed { i, title ->
                                RailMenuItem(page == i, { selectPage(i) }, icons[i], title)
                            }
                        }
                        railFooter()
                    }
                }
                if (hasCustomBg && app.cardBlur > 0.5f && rootBackdrop != null) {
                    Box(
                        modifier = Modifier
                            .width(212.dp)
                            .fillMaxHeight()
                            .glass(
                                backdrop = rootBackdrop,
                                shape = GlassShape(0.dp),
                                style = GlassDefaults.style(isDark),
                                material = GlassMaterial(
                                    blurRadius = app.cardBlur.dp,
                                    first = GlassColorLayer(
                                        MiuixTheme.colorScheme.surface.copy(alpha = app.cardOpacity),
                                        GlassColorBlendMode.SrcOver
                                    )
                                ),
                                shading = false
                            )
                    ) {
                        NavigationRail(
                            expanded = true, expandedWidth = 212.dp,
                            color = Color.Transparent,
                            header = { railHeader() }
                        ) {
                            railContent()
                        }
                    }
                } else {
                    NavigationRail(
                        expanded = true, expandedWidth = 212.dp,
                        color = if (hasCustomBg) MiuixTheme.colorScheme.surface.copy(alpha = app.cardOpacity) else MiuixTheme.colorScheme.surface,
                        header = { railHeader() }
                    ) {
                        railContent()
                    }
                }
            }
            val transparentSurface = hasCustomBg
            val floatingGlassBar = mobile && LocalGlassLevel.current != GlassLevel.Off
            val contentBackdrop = rememberLayerBackdrop()
            val mainTabListStates = remember { List(mobileTabs.size) { androidx.compose.foundation.lazy.LazyListState() } }
            val currentTabIdx = mobileTabs.indexOfFirst { it.first == page }.coerceAtLeast(0)
            val mainContentScaffold: @Composable () -> Unit = {
            if (mobile) {
                val density = LocalDensity.current
                val statusBarTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
                var topBarHeightDp by remember { mutableStateOf(statusBarTop + 56.dp) }
                var dockedBottomBarHeightDp by remember { mutableStateOf(80.dp) }
                val activeScrolled = mainTabListStates.getOrNull(currentTabIdx)?.canScrollBackward == true
                Scaffold(
                    modifier = Modifier.fillMaxSize(),
                    containerColor = Color.Transparent,
                    contentWindowInsets = WindowInsets(0, 0, 0, 0)
                ) { _ ->
                Box(modifier = Modifier.fillMaxSize()) {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .layerBackdrop(contentBackdrop)
                    ) {
                        PageBackgroundLayer(bgBitmap = bgBitmap, opacity = app.bgOpacity, blur = app.bgBlur)
                        AnimatedContent(
                            targetState = currentTabIdx,
                            transitionSpec = {
                                val forward = targetState > initialState
                                val slideSpec = spring<IntOffset>(dampingRatio = 0.88f, stiffness = 420f)
                                (slideInHorizontally(slideSpec) { if (forward) it / 3 else -it / 3 } +
                                    fadeIn(tween(180))) togetherWith
                                    (slideOutHorizontally(slideSpec) { if (forward) -it / 4 else it / 4 } +
                                        fadeOut(tween(140)))
                            },
                            modifier = Modifier.fillMaxSize()
                        ) { tabIdx ->
                            val targetPage = mobileTabs[tabIdx].first
                            val tabListState = mainTabListStates[tabIdx]
                            val emptyText = when {
                                targetPage == 1 && app.state.groups.isEmpty() -> "暂无代理节点"
                                targetPage == 2 && app.state.profiles.isEmpty() -> "还没添加配置呢，先添加一个吧"
                                else -> null
                            }
                            Box(modifier = Modifier.fillMaxSize()) {
                                if (emptyText != null) {
                                    Text(
                                        text = emptyText,
                                        style = MiuixTheme.textStyles.body1,
                                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                        modifier = Modifier.align(Alignment.Center)
                                    )
                                } else {
                                    LazyColumn(
                                        state = tabListState,
                                        modifier = Modifier.fillMaxSize(),
                                        contentPadding = PaddingValues(
                                            start = 12.dp,
                                            end = 12.dp,
                                            top = topBarHeightDp + 4.dp,
                                            bottom = when {
                                                floatingGlassBar && targetPage == 2 -> 172.dp
                                                floatingGlassBar -> 112.dp
                                                targetPage == 2 -> dockedBottomBarHeightDp + 88.dp
                                                else -> dockedBottomBarHeightDp + 24.dp
                                            }
                                        )
                                    ) {
                                        when (targetPage) {
                                            0 -> item { OverviewDashboard(app) }
                                            1 -> item { ProxyPage(app) }
                                            2 -> item { Profiles(app) }
                                            5 -> item { SettingsPage(app, null) { settingsStack = settingsStack + it } }
                                        }
                                    }
                                }
                                if (targetPage == 2) {
                                    var addFabBounds by remember { mutableStateOf(Rect.Zero) }
                                    Box(
                                        modifier = Modifier
                                            .align(Alignment.BottomEnd)
                                            .padding(
                                                end = 20.dp,
                                                bottom = if (floatingGlassBar) 104.dp else dockedBottomBarHeightDp + 16.dp
                                            )
                                    ) {
                                        AdaptiveFab(
                                            onClick = { addMenuOpen = true },
                                            modifier = Modifier.onGloballyPositioned { addFabBounds = it.boundsInWindow() }
                                        ) {
                                            Icon(
                                                imageVector = symbols.Add.toImageVector(),
                                                contentDescription = "添加配置",
                                                tint = MiuixTheme.colorScheme.onPrimary
                                            )
                                        }
                                        val pluginSources = app.state.plugins.filter {
                                            it.flag("enabled") && it["profileSource"] is JsonObject
                                        }
                                        val addEntries = remember(pluginSources) {
                                            val addItems = buildList {
                                                add(
                                                    DropdownItem(
                                                        text = "链接",
                                                        summary = "填写订阅 URL 地址",
                                                        icon = { m -> Icon(symbols.Link.toImageVector(), null, m.size(20.dp)) },
                                                        onClick = {
                                                            addMenuOpen = false
                                                            urlDialogOpen = true
                                                        }
                                                    )
                                                )
                                                add(
                                                    DropdownItem(
                                                        text = "文件",
                                                        summary = "从本地导入 YAML 配置",
                                                        icon = { m -> Icon(symbols.Folder.toImageVector(), null, m.size(20.dp)) },
                                                        onClick = {
                                                            addMenuOpen = false
                                                            app.localFile()
                                                        }
                                                    )
                                                )
                                                if (pluginSources.isNotEmpty()) {
                                                    add(
                                                        DropdownItem(
                                                            text = "插件导入",
                                                            summary = "通过已安装插件登录或导入",
                                                            icon = { m -> Icon(symbols.Widget.toImageVector(), null, m.size(20.dp)) },
                                                            children = pluginSources.map { plugin ->
                                                                val src = plugin["profileSource"].record()
                                                                DropdownItem(
                                                                    text = src.text("menuTitle").ifBlank { plugin.text("name") },
                                                                    summary = src.text("menuSummary").ifBlank { null },
                                                                    icon = { m -> Icon(symbols.Widget.toImageVector(), null, m.size(18.dp)) },
                                                                    onClick = {
                                                                        addMenuOpen = false
                                                                        if (src.rows("fields").isEmpty()) {
                                                                            val label = "正在通过 ${src.text("menuTitle").ifBlank { plugin.text("name") }} 导入订阅…"
                                                                            app.pluginLogin(plugin.text("id"), emptyObject, label = label) {}
                                                                        } else {
                                                                            activeLoginPlugin = plugin
                                                                        }
                                                                    }
                                                                )
                                                            }
                                                        )
                                                    )
                                                }
                                            }
                                            listOf(DropdownEntry(items = addItems))
                                        }
                                        AdaptiveCascadingListPopup(
                                            show = addMenuOpen,
                                            alignment = PopupPositionProvider.Align.TopEnd,
                                            anchorBounds = addFabBounds,
                                            secondary = true,
                                            onDismissRequest = { addMenuOpen = false },
                                            entries = addEntries
                                        )
                                    }
                                }
                            }
                        }
                    }
                    GlassTopAppBar(
                        modifier = Modifier
                            .align(Alignment.TopCenter)
                            .onSizeChanged { topBarHeightDp = with(density) { it.height.toDp() } },
                        title = "NovaClash",
                        expandable = false,
                        progressiveBlur = true,
                        defaultWindowInsetsPadding = true,
                        backdrop = contentBackdrop,
                        isContentScrolled = activeScrolled,
                        bandBrush = GlassTopAppBarDefaults.bandBrush(
                            MiuixTheme.colorScheme.surface.copy(alpha = if (hasCustomBg) 0.55f else 0.88f)
                        ),
                        navigationIcon = {
                            Image(
                                painter = painterResource(Res.drawable.app_icon),
                                contentDescription = "NovaClash",
                                modifier = Modifier.padding(start = 14.dp, end = 6.dp).size(28.dp)
                            )
                        }
                    )
                    val selectedTabIdx = mobileTabs.indexOfFirst { it.first == page }.coerceAtLeast(0)
                    AdaptiveNavigationBar(
                        items = navItems,
                        selectedIndex = selectedTabIdx,
                        onSelect = { idx ->
                            selectPage(mobileTabs[idx].first)
                        },
                        backdropOverride = contentBackdrop,
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .onSizeChanged {
                                if (!floatingGlassBar) dockedBottomBarHeightDp = with(density) { it.height.toDp() }
                            }
                    )
                }
                }
            } else {
            Scaffold(
                modifier = Modifier.fillMaxSize(),
                containerColor = if (transparentSurface) Color.Transparent else MiuixTheme.colorScheme.surface,
                contentWindowInsets = WindowInsets.systemBars,
                topBar = {
                    val dragMod = if (!app.desktop) Modifier else Modifier.pointerInput(Unit) {
                        detectDragGestures(onDragStart = { app.window("start_dragging") }) { _, _ -> }
                    }
                    SmallTopAppBar(
                        title = "",
                        color = if (transparentSurface) Color.Transparent else MiuixTheme.colorScheme.surface,
                        modifier = dragMod,
                        actions = {
                            if (app.desktop && !macDesktop) {
                                IconButton(onClick = { app.window("minimize") }) {
                                    Box(
                                        modifier = Modifier
                                            .size(width = 13.dp, height = 1.8.dp)
                                            .clip(CircleShape)
                                            .background(MiuixTheme.colorScheme.onSurface)
                                    )
                                }
                                IconButton(onClick = { app.window("close") }) {
                                    Icon(symbols.Close1.toImageVector(), "关闭")
                                }
                            }
                        }
                    )
                },
                bottomBar = {
                    if (!wide) {
                        NavigationBar {
                            pages.forEachIndexed { i, title ->
                                NavigationBarItem(page == i, { selectPage(i) }, icons[i], title)
                            }
                        }
                    }
                }
            ) { padding ->
                AnimatedContent(
                    targetState = page to settingsStack,
                    transitionSpec = {
                        when (pageAnim) {
                            "无" -> EnterTransition.None togetherWith ExitTransition.None
                            "滑动" -> {
                                val (fromPage, fromStack) = initialState
                                val (toPage, toStack) = targetState
                                when {
                                    fromPage == toPage && toStack.size > fromStack.size -> {
                                        (slideInHorizontally(tween(240, easing = FastOutSlowInEasing)) { it / 5 } +
                                            fadeIn(tween(200))) togetherWith
                                            (slideOutHorizontally(tween(220, easing = FastOutSlowInEasing)) { -it / 8 } +
                                                fadeOut(tween(160)))
                                    }
                                    fromPage == toPage && toStack.size < fromStack.size -> {
                                        (slideInHorizontally(tween(240, easing = FastOutSlowInEasing)) { -it / 5 } +
                                            fadeIn(tween(200))) togetherWith
                                            (slideOutHorizontally(tween(220, easing = FastOutSlowInEasing)) { it / 8 } +
                                                fadeOut(tween(160)))
                                    }
                                    else -> {
                                        (fadeIn(tween(200)) +
                                            slideInVertically(tween(220, easing = FastOutSlowInEasing)) { it / 28 }) togetherWith
                                            fadeOut(tween(150))
                                    }
                                }
                            }
                            else -> fadeIn(tween(220)) togetherWith fadeOut(tween(180))
                        }
                    },
                    modifier = Modifier.padding(padding).fillMaxSize()
                ) { (targetPage, targetStack) ->
                    val targetSubpage = targetStack.lastOrNull()
                    val emptyText = when {
                        targetPage == 1 && app.state.groups.isEmpty() -> "暂无代理节点"
                        targetPage == 2 && app.state.profiles.isEmpty() -> "还没添加配置呢，先添加一个吧"
                        targetPage == 3 && app.state.rules.isEmpty() -> "暂无分流规则"
                        targetPage == 4 && app.state.plugins.isEmpty() -> "暂无已安装插件"
                        else -> null
                    }
                    val pageFab: (@Composable BoxScope.() -> Unit)? = when (targetPage) {
                        2 -> {
                            {
                                var addFabBounds by remember { mutableStateOf(Rect.Zero) }
                                Box(
                                    modifier = Modifier
                                        .align(Alignment.BottomEnd)
                                        .padding(
                                            end = if (mobile) 20.dp else 24.dp,
                                            bottom = when {
                                                floatingGlassBar -> 104.dp
                                                mobile -> 16.dp
                                                else -> 24.dp
                                            }
                                        )
                                ) {
                                    AdaptiveFab(
                                        onClick = { addMenuOpen = true },
                                        modifier = Modifier.onGloballyPositioned { addFabBounds = it.boundsInWindow() }
                                    ) {
                                        Icon(
                                            imageVector = symbols.Add.toImageVector(),
                                            contentDescription = "添加配置",
                                            tint = MiuixTheme.colorScheme.onPrimary
                                        )
                                    }
                                    val pluginSources = app.state.plugins.filter {
                                        it.flag("enabled") && it["profileSource"] is JsonObject
                                    }
                                    val addEntries = remember(pluginSources) {
                                        val addItems = buildList {
                                            add(
                                                DropdownItem(
                                                    text = "链接",
                                                    summary = "从订阅链接导入",
                                                    icon = { m -> Icon(symbols.Link.toImageVector(), null, m.size(20.dp)) },
                                                    onClick = {
                                                        addMenuOpen = false
                                                        urlDialogOpen = true
                                                    }
                                                )
                                            )
                                            add(
                                                DropdownItem(
                                                    text = "文件",
                                                    summary = "选择本地 YAML 文件",
                                                    icon = { m -> Icon(symbols.Folder.toImageVector(), null, m.size(20.dp)) },
                                                    onClick = {
                                                        addMenuOpen = false
                                                        app.localFile()
                                                    }
                                                )
                                            )
                                            if (pluginSources.isNotEmpty()) {
                                                add(
                                                    DropdownItem(
                                                        text = "插件导入",
                                                        summary = "通过已安装插件登录或导入",
                                                        icon = { m -> Icon(symbols.Widget.toImageVector(), null, m.size(20.dp)) },
                                                        children = pluginSources.map { plugin ->
                                                            val src = plugin["profileSource"].record()
                                                            DropdownItem(
                                                                text = src.text("menuTitle").ifBlank { plugin.text("name") },
                                                                summary = src.text("menuSummary").ifBlank { null },
                                                                icon = { m -> Icon(symbols.Widget.toImageVector(), null, m.size(18.dp)) },
                                                                onClick = {
                                                                    addMenuOpen = false
                                                                    if (src.rows("fields").isEmpty()) {
                                                                        val label = "正在通过 ${src.text("menuTitle").ifBlank { plugin.text("name") }} 导入订阅…"
                                                                        app.pluginLogin(plugin.text("id"), emptyObject, label = label) {}
                                                                    } else {
                                                                        activeLoginPlugin = plugin
                                                                    }
                                                                }
                                                            )
                                                        }
                                                    )
                                                )
                                            }
                                        }
                                        listOf(DropdownEntry(items = addItems))
                                    }
                                    AdaptiveCascadingListPopup(
                                        show = addMenuOpen,
                                        alignment = PopupPositionProvider.Align.TopEnd,
                                        anchorBounds = addFabBounds,
                                        secondary = true,
                                        onDismissRequest = { addMenuOpen = false },
                                        entries = addEntries
                                    )
                                }
                            }
                        }
                        4 -> {
                            {
                                Box(
                                    modifier = Modifier
                                        .align(Alignment.BottomEnd)
                                        .padding(
                                            end = if (mobile) 20.dp else 24.dp,
                                            bottom = when {
                                                floatingGlassBar -> 104.dp
                                                mobile -> 16.dp
                                                else -> 24.dp
                                            }
                                        )
                                ) {
                                    AdaptiveFab(onClick = { app.importPluginFile() }) {
                                        Icon(
                                            imageVector = symbols.Add.toImageVector(),
                                            contentDescription = "导入插件",
                                            tint = MiuixTheme.colorScheme.onPrimary
                                        )
                                    }
                                }
                            }
                        }
                        else -> null
                    }
                    if (emptyText != null) {
                        Box(modifier = Modifier.fillMaxSize()) {
                            Text(
                                text = emptyText,
                                style = MiuixTheme.textStyles.body1,
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                modifier = Modifier.align(Alignment.Center)
                            )
                            pageFab?.invoke(this)
                        }
                    } else if (targetPage == 5 && targetSubpage != null) {
                        val subBackdrop = rememberLayerBackdrop()
                        val listState = rememberLazyListState()
                        val clearBand = remember { Brush.verticalGradient(listOf(Color.Transparent, Color.Transparent)) }
                        Scaffold(
                            modifier = Modifier.fillMaxSize(),
                            containerColor = if (transparentSurface) Color.Transparent else MiuixTheme.colorScheme.surface,
                            contentWindowInsets = WindowInsets(0, 0, 0, 0),
                            topBar = {
                                GlassTopAppBar(
                                    title = targetSubpage,
                                    expandable = false,
                                    progressiveBlur = false,
                                    defaultWindowInsetsPadding = mobile,
                                    backdrop = if (transparentSurface) rootBackdrop else subBackdrop,
                                    isContentScrolled = listState.canScrollBackward,
                                    bandBrush = if (transparentSurface) clearBand else GlassTopAppBarDefaults.bandBrush(MiuixTheme.colorScheme.surface),
                                    navigationIcon = {
                                        GlassIconButton(onClick = { settingsStack = settingsStack.dropLast(1) }) {
                                            Icon(
                                                imageVector = symbols.Back.toImageVector(),
                                                contentDescription = "返回",
                                                tint = MiuixTheme.colorScheme.onSurface
                                            )
                                        }
                                    }
                                )
                            }
                        ) { innerPadding ->
                            Box(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .then(
                                        if (transparentSurface) Modifier
                                        else Modifier
                                            .layerBackdrop(subBackdrop)
                                            .background(MiuixTheme.colorScheme.surface)
                                    )
                            ) {
                                var subRuleQuery by remember { mutableStateOf("") }
                                Box(modifier = Modifier.fillMaxSize()) {
                                    if (targetSubpage == "规则" && app.state.rules.isEmpty()) {
                                        Text(
                                            text = "暂无分流规则",
                                            style = MiuixTheme.textStyles.body1,
                                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                            modifier = Modifier.align(Alignment.Center)
                                        )
                                    } else if (targetSubpage == "插件" && app.state.plugins.isEmpty()) {
                                        Text(
                                            text = "暂无已安装插件",
                                            style = MiuixTheme.textStyles.body1,
                                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                            modifier = Modifier.align(Alignment.Center)
                                        )
                                    } else {
                                        LazyColumn(
                                            state = listState,
                                            modifier = Modifier
                                                .fillMaxSize()
                                                .then(if (!mobile) Modifier.verticalScrollBar(listState) else Modifier),
                                            contentPadding = PaddingValues(
                                                start = if (wide) 24.dp else 12.dp,
                                                end = if (wide) 24.dp else 12.dp,
                                                top = innerPadding.calculateTopPadding() + 8.dp,
                                                bottom = when {
                                                    floatingGlassBar && targetSubpage == "插件" -> 172.dp
                                                    floatingGlassBar -> 112.dp
                                                    targetSubpage == "插件" -> 88.dp
                                                    else -> 32.dp
                                                }
                                            )
                                        ) {
                                            when (targetSubpage) {
                                                "规则" -> ruleList(app, subRuleQuery) { subRuleQuery = it }
                                                "插件" -> item { PluginsPage(app) }
                                                else -> item { SettingsPage(app, targetSubpage) { settingsStack = settingsStack + it } }
                                            }
                                        }
                                    }
                                    if (targetSubpage == "插件") {
                                        Box(
                                            modifier = Modifier
                                                .align(Alignment.BottomEnd)
                                                .padding(
                                                    end = if (mobile) 20.dp else 24.dp,
                                                    bottom = when {
                                                        floatingGlassBar -> 104.dp
                                                        mobile -> 16.dp
                                                        else -> 24.dp
                                                    }
                                                )
                                        ) {
                                            AdaptiveFab(onClick = { app.importPluginFile() }) {
                                                Icon(
                                                    imageVector = symbols.Add.toImageVector(),
                                                    contentDescription = "导入插件",
                                                    tint = MiuixTheme.colorScheme.onPrimary
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        var query by remember { mutableStateOf("") }
                        val pageListState = rememberLazyListState()
                        Box(modifier = Modifier.fillMaxSize()) {
                            LazyColumn(
                                state = pageListState,
                                modifier = Modifier
                                    .fillMaxSize()
                                    .then(if (!mobile) Modifier.verticalScrollBar(pageListState) else Modifier),
                                contentPadding = PaddingValues(
                                    start = if (wide) 24.dp else 12.dp,
                                    end = if (wide) 24.dp else 12.dp,
                                    top = 8.dp,
                                    bottom = when {
                                        floatingGlassBar && (targetPage == 2 || targetPage == 4) -> 172.dp
                                        floatingGlassBar -> 112.dp
                                        mobile && (targetPage == 2 || targetPage == 4) -> 88.dp
                                        else -> 32.dp
                                    }
                                )
                            ) {
                                when (targetPage) {
                                    0 -> item { OverviewDashboard(app) }
                                    1 -> item { ProxyPage(app) }
                                    2 -> item { Profiles(app) }
                                    3 -> ruleList(app, query) { query = it }
                                    4 -> item { PluginsPage(app) }
                                    5 -> item { SettingsPage(app, null) { settingsStack = settingsStack + it } }
                                }
                            }
                            pageFab?.invoke(this)
                        }
                    }
                }
            }
            }
            }
            Box(modifier = Modifier.weight(1f).fillMaxHeight()) {
                if (mobile) {
                    val navStack = remember(settingsStack) { listOf("__root__") + settingsStack }
                    PlatformSubpageHost(
                        backStack = navStack,
                        onBack = {
                            if (settingsStack.isNotEmpty()) {
                                settingsStack = settingsStack.dropLast(1)
                            }
                        }
                    ) { route ->
                        if (route == "__root__") {
                            mainContentScaffold()
                        } else {
                            val subBackdrop = rememberLayerBackdrop()
                            val listState = rememberLazyListState()
                            val density = LocalDensity.current
                            val statusBarTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
                            val navBarBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
                            var subTopBarHeightDp by remember { mutableStateOf(statusBarTop + 56.dp) }
                            Scaffold(
                                modifier = Modifier.fillMaxSize(),
                                containerColor = Color.Transparent,
                                contentWindowInsets = WindowInsets(0, 0, 0, 0)
                            ) { _ ->
                            Box(modifier = Modifier.fillMaxSize()) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .layerBackdrop(subBackdrop)
                                ) {
                                    PageBackgroundLayer(bgBitmap = bgBitmap, opacity = app.bgOpacity, blur = app.bgBlur)
                                    var subRuleQuery by remember { mutableStateOf("") }
                                    if (route == "规则" && app.state.rules.isEmpty()) {
                                        Text(
                                            text = "暂无分流规则",
                                            style = MiuixTheme.textStyles.body1,
                                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                            modifier = Modifier.align(Alignment.Center)
                                        )
                                    } else if (route == "插件" && app.state.plugins.isEmpty()) {
                                        Text(
                                            text = "暂无已安装插件",
                                            style = MiuixTheme.textStyles.body1,
                                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                            modifier = Modifier.align(Alignment.Center)
                                        )
                                    } else {
                                        LazyColumn(
                                            state = listState,
                                            modifier = Modifier
                                                .fillMaxSize()
                                                .then(if (!mobile) Modifier.verticalScrollBar(listState) else Modifier),
                                            contentPadding = PaddingValues(
                                                start = 12.dp,
                                                end = 12.dp,
                                                top = subTopBarHeightDp + 4.dp,
                                                bottom = navBarBottom + if (route == "插件") 88.dp else 32.dp
                                            )
                                        ) {
                                            when (route) {
                                                "规则" -> ruleList(app, subRuleQuery) { subRuleQuery = it }
                                                "插件" -> item { PluginsPage(app) }
                                                else -> item { SettingsPage(app, route) { settingsStack = settingsStack + it } }
                                            }
                                        }
                                    }
                                    if (route == "插件") {
                                        Box(
                                            modifier = Modifier
                                                .align(Alignment.BottomEnd)
                                                .padding(end = 20.dp, bottom = navBarBottom + 24.dp)
                                        ) {
                                            AdaptiveFab(onClick = { app.importPluginFile() }) {
                                                Icon(
                                                    imageVector = symbols.Add.toImageVector(),
                                                    contentDescription = "导入插件",
                                                    tint = MiuixTheme.colorScheme.onPrimary
                                                )
                                            }
                                        }
                                    }
                                }
                                GlassTopAppBar(
                                    modifier = Modifier
                                        .align(Alignment.TopCenter)
                                        .onSizeChanged { subTopBarHeightDp = with(density) { it.height.toDp() } },
                                    title = route,
                                    expandable = false,
                                    progressiveBlur = true,
                                    defaultWindowInsetsPadding = true,
                                    backdrop = subBackdrop,
                                    isContentScrolled = listState.canScrollBackward,
                                    bandBrush = GlassTopAppBarDefaults.bandBrush(
                                        MiuixTheme.colorScheme.surface.copy(alpha = if (hasCustomBg) 0.55f else 0.88f)
                                    ),
                                    navigationIcon = {
                                        GlassIconButton(onClick = { settingsStack = settingsStack.dropLast(1) }) {
                                            Icon(
                                                imageVector = symbols.Back.toImageVector(),
                                                contentDescription = "返回",
                                                tint = MiuixTheme.colorScheme.onSurface
                                            )
                                        }
                                    }
                                )
                            }
                            }
                        }
                    }
                } else {
                    mainContentScaffold()
                }
            }
        }
        AddUrlDialog(app, urlDialogOpen) { urlDialogOpen = false }
        PluginLoginDialog(app, activeLoginPlugin) { activeLoginPlugin = null }
        UpdateDialog(app)
        WindowDialog(
            show = app.importingLabel != null,
            title = "正在导入订阅",
            onDismissRequest = {}
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                InfiniteProgressIndicator(size = 22.dp)
                Text(
                    text = app.importingLabel.orEmpty(),
                    style = MiuixTheme.textStyles.body2,
                    color = MiuixTheme.colorScheme.onSurface
                )
            }
        }
        WindowDialog(
            show = app.needsService,
            title = "需要系统服务支持",
            summary = "启用虚拟网卡 (TUN) 需要系统服务权限。安装 NovaClash 系统服务后，后续开启 TUN 无需再弹出管理员确认。",
            onDismissRequest = { app.needsService = false }
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                TextButton(
                    text = "安装系统服务",
                    onClick = { app.installService() },
                    modifier = Modifier.fillMaxWidth(),
                    colors = ButtonDefaults.textButtonColorsPrimary(),
                    enabled = !app.busy
                )
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    TextButton("取消", { app.needsService = false }, Modifier.weight(1f))
                    TextButton("以管理员重启", { app.relaunchAsAdmin() }, Modifier.weight(1f), enabled = !app.busy)
                }
            }
        }
        WindowDialog(
            show = app.needsElevation,
            title = "需要管理员权限",
            summary = "启用虚拟网卡 (TUN) 需要管理员权限，是否以管理员身份重启 NovaClash？",
            onDismissRequest = { app.needsElevation = false }
        ) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                TextButton("取消", { app.needsElevation = false }, Modifier.weight(1f))
                TextButton("以管理员重启", { app.relaunchAsAdmin() }, Modifier.weight(1f))
            }
        }
        WindowDialog(
            show = app.message.isNotEmpty(), title = "提示", summary = app.message,
            onDismissRequest = { app.message = "" }
        ) { TextButton("知道了", { app.message = "" }, Modifier.fillMaxWidth()) }
    }
}

@Composable
private fun PluginLoginDialog(
    app: ClashStore,
    plugin: JsonObject?,
    onDismiss: () -> Unit,
) {
    if (plugin == null) return
    key(plugin.text("id")) {
        val src = plugin["profileSource"].record()
        val pluginId = plugin.text("id")
        val title = src.text("dialogTitle").ifBlank { plugin.text("name") }
        val submitLabel = src.text("submitLabel").ifBlank { "登录并导入" }
        val fields = src.rows("fields")
        val states = remember(pluginId) {
            fields.associate { f -> f.text("key") to androidx.compose.foundation.text.input.TextFieldState(f.text("default")) }
        }
        val showPwd = remember(pluginId) { mutableStateMapOf<String, Boolean>() }
        var error by remember { mutableStateOf<String?>(null) }
        var submitting by remember { mutableStateOf(false) }

        WindowDialog(
            show = true,
            title = title,
            summary = if (submitting) "正在登录并获取订阅，请稍候…" else (error ?: src.text("menuSummary").ifBlank { null }),
            onDismissRequest = { if (!submitting) onDismiss() }
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                fields.forEach { field ->
                    val fKey = field.text("key")
                    val label = field.text("label")
                    val kind = field.text("kind").ifBlank { "text" }
                    val tfState = states[fKey] ?: rememberTextFieldState("")
                    val isPassword = kind == "password"
                    val revealed = showPwd[fKey] == true
                    val maskTransform = remember {
                        OutputTransformation {
                            for (i in 0 until length) {
                                replace(i, i + 1, "•")
                            }
                        }
                    }
                    TextField(
                        state = tfState,
                        label = label,
                        enabled = !submitting,
                        lineLimits = TextFieldLineLimits.SingleLine,
                        keyboardOptions = if (isPassword) {
                            KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false)
                        } else {
                            KeyboardOptions.Default
                        },
                        outputTransformation = if (isPassword && !revealed) maskTransform else null,
                        trailingIcon = if (isPassword) {
                            {
                                IconButton(onClick = { showPwd[fKey] = !revealed }, enabled = !submitting) {
                                    Icon(
                                        imageVector = (if (revealed) symbols.Hide else symbols.Show).toImageVector(),
                                        contentDescription = if (revealed) "隐藏密码" else "显示密码",
                                        modifier = Modifier.size(18.dp)
                                    )
                                }
                            }
                        } else null,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
                if (submitting) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        InfiniteProgressIndicator(size = 18.dp)
                        Text(
                            text = "正在验证账号并拉取订阅配置…",
                            style = MiuixTheme.textStyles.body2,
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                        )
                    }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    TextButton("取消", onDismiss, Modifier.weight(1f), enabled = !submitting)
                    TextButton(
                        text = if (submitting) "导入中…" else submitLabel,
                        enabled = !submitting && !app.busy,
                        modifier = Modifier.weight(1f),
                        onClick = {
                            val missing = fields.firstOrNull { f ->
                                f.flag("required") && (states[f.text("key")]?.text?.toString()?.trim().isNullOrEmpty())
                            }
                            if (missing != null) {
                                error = "请填写${missing.text("label")}"
                                return@TextButton
                            }
                            error = null
                            submitting = true
                            val form = JsonObject(
                                fields.associate { f ->
                                    val k = f.text("key")
                                    val raw = states[k]?.text?.toString().orEmpty()
                                    val value = if (f.text("kind") == "password") raw else raw.trim()
                                    k to JsonPrimitive(value)
                                }
                            )
                            app.pluginLogin(
                                pluginId = pluginId,
                                form = form,
                                onError = { msg ->
                                    submitting = false
                                    error = msg
                                },
                                done = {
                                    submitting = false
                                    onDismiss()
                                }
                            )
                        }
                    )
                }
            }
        }
    }
}

private fun formatUpdateBytes(bytes: Long): String {
    if (bytes <= 0L) return "0 B"
    val kb = 1024.0
    val mb = kb * 1024.0
    return when {
        bytes >= mb -> "${((bytes / mb) * 10).toLong() / 10.0} MB"
        bytes >= kb -> "${((bytes / kb) * 10).toLong() / 10.0} KB"
        else -> "$bytes B"
    }
}

@Composable
private fun UpdateDialog(app: ClashStore) {
    val info = app.updateInfo
    val latestVer = info?.text("latestVersion").orEmpty()
    val currentVer = info?.text("currentVersion").orEmpty().ifBlank { "0.1.0-rc11" }
    val notes = info?.text("notes").orEmpty().trim()
    val assetName = info?.text("assetName").orEmpty()
    val assetSize = info?.text("assetSize")?.toLongOrNull() ?: 0L
    val downloading = app.updateDownloadStatus == "downloading"
    val ready = app.updateDownloadStatus == "ready"
    val hasError = app.updateDownloadStatus == "error"

    WindowDialog(
        show = app.updateDialogOpen && info != null,
        title = "发现新版本 v$latestVer",
        summary = "当前版本 v$currentVer" + if (assetSize > 0L) " · 安装包 ${formatUpdateBytes(assetSize)}" else "",
        onDismissRequest = { if (!downloading) app.updateDialogOpen = false }
    ) {
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f, fill = false)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                if (notes.isNotBlank()) {
                    Text(
                        text = notes,
                        style = MiuixTheme.textStyles.body2,
                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                    )
                }
                if (assetName.isNotBlank()) {
                    Text(
                        text = "安装包：$assetName",
                        style = MiuixTheme.textStyles.footnote1,
                        color = MiuixTheme.colorScheme.onSurfaceVariantActions
                    )
                }
                WindowDropdownPreference(
                    items = app.updateMirrors,
                    title = "下载线路",
                    summary = "如遇无法直连请尝试切换",
                    enabled = !downloading,
                    selectedIndex = app.updateMirrors.indexOf(app.updateMirror).coerceAtLeast(0),
                    onSelectedIndexChange = { idx ->
                        app.chooseUpdateMirror(app.updateMirrors[idx])
                    }
                )
                if (downloading) {
                    val total = app.updateTotalBytes.coerceAtLeast(assetSize)
                    val progress = if (total > 0L) {
                        (app.updateDownloadedBytes.toFloat() / total.toFloat()).coerceIn(0f, 1f)
                    } else {
                        null
                    }
                    LinearProgressIndicator(
                        progress = progress,
                        modifier = Modifier.fillMaxWidth()
                    )
                    val progressText = buildString {
                        append(formatUpdateBytes(app.updateDownloadedBytes))
                        if (total > 0L) {
                            append(" / ")
                            append(formatUpdateBytes(total))
                        }
                        if (app.updateSpeedBps > 0L) {
                            append(" · ")
                            append(formatUpdateBytes(app.updateSpeedBps))
                            append("/s")
                        }
                    }
                    Text(
                        text = progressText,
                        style = MiuixTheme.textStyles.footnote1,
                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary
                    )
                } else if (ready) {
                    Text(
                        text = "安装包下载完成，点击下方按钮立即安装。",
                        style = MiuixTheme.textStyles.body2,
                        color = MiuixTheme.colorScheme.primary
                    )
                } else if (hasError && app.updateError.isNotBlank()) {
                    Text(
                        text = app.updateError,
                        style = MiuixTheme.textStyles.footnote1,
                        color = Color(0xFFD93025)
                    )
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                TextButton(
                    text = if (downloading) "后台下载" else "稍后再说",
                    onClick = { app.updateDialogOpen = false },
                    modifier = Modifier.weight(1f)
                )
                if (ready) {
                    TextButton(
                        text = "立即安装",
                        onClick = { app.installDownloadedUpdate() },
                        modifier = Modifier.weight(1f),
                        colors = ButtonDefaults.textButtonColorsPrimary()
                    )
                } else {
                    TextButton(
                        text = when {
                            downloading -> "下载中…"
                            hasError -> "重试下载"
                            else -> "立即下载"
                        },
                        enabled = !downloading,
                        onClick = { app.startUpdateDownload() },
                        modifier = Modifier.weight(1f),
                        colors = ButtonDefaults.textButtonColorsPrimary()
                    )
                }
            }
        }
    }
}
