import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import top.yukonga.miuix.kmp.basic.*
import top.yukonga.miuix.kmp.blur.Backdrop
import top.yukonga.miuix.kmp.glass.*
import top.yukonga.miuix.kmp.material.*
import top.yukonga.miuix.kmp.preference.OverlayDropdownPreference
import top.yukonga.miuix.kmp.theme.Colors
import top.yukonga.miuix.kmp.theme.MiuixTheme
import top.yukonga.miuix.kmp.window.WindowCascadingListPopup

enum class GlassLevel { Off, Standard, Ultra }

fun resolveGlassLevel(value: String): GlassLevel = when (value) {
    "极致" -> if (isMobile()) GlassLevel.Ultra else GlassLevel.Standard
    "标准" -> GlassLevel.Standard
    else -> GlassLevel.Off
}

class GlassPopupRequest(
    val id: Any,
    val anchorBounds: Rect,
    val entries: List<DropdownEntry>,
    val onDismissRequest: () -> Unit,
    val horizontalAlignment: Alignment.Horizontal = Alignment.Start,
    val maxHeight: Dp? = null,
    val secondary: Boolean = false,
)

class GlassPopupHostState {
    var request by mutableStateOf<GlassPopupRequest?>(null)
    var show by mutableStateOf(false)
}

val LocalGlassLevel = compositionLocalOf { GlassLevel.Off }
val LocalGlassBackdrop = compositionLocalOf<Backdrop?> { null }
val LocalIsDarkTheme = compositionLocalOf { false }
val LocalGlassPopupHost = compositionLocalOf<GlassPopupHostState?> { null }
val LocalHasCustomBg = compositionLocalOf { false }
val LocalCardOpacity = compositionLocalOf { 0.85f }
val LocalCardBlur = compositionLocalOf { 12f }

@Composable
fun rememberAnimatedMiuixColors(target: Colors): Colors {
    val spec = remember { tween<Color>(durationMillis = 320, easing = FastOutSlowInEasing) }
    val primary by animateColorAsState(target.primary, spec)
    val onPrimary by animateColorAsState(target.onPrimary, spec)
    val primaryContainer by animateColorAsState(target.primaryContainer, spec)
    val onPrimaryContainer by animateColorAsState(target.onPrimaryContainer, spec)
    val secondary by animateColorAsState(target.secondary, spec)
    val onSecondary by animateColorAsState(target.onSecondary, spec)
    val secondaryContainer by animateColorAsState(target.secondaryContainer, spec)
    val onSecondaryContainer by animateColorAsState(target.onSecondaryContainer, spec)
    val tertiaryContainer by animateColorAsState(target.tertiaryContainer, spec)
    val onTertiaryContainer by animateColorAsState(target.onTertiaryContainer, spec)
    val background by animateColorAsState(target.background, spec)
    val onBackground by animateColorAsState(target.onBackground, spec)
    val onBackgroundVariant by animateColorAsState(target.onBackgroundVariant, spec)
    val surface by animateColorAsState(target.surface, spec)
    val onSurface by animateColorAsState(target.onSurface, spec)
    val surfaceVariant by animateColorAsState(target.surfaceVariant, spec)
    val onSurfaceSecondary by animateColorAsState(target.onSurfaceSecondary, spec)
    val onSurfaceVariantSummary by animateColorAsState(target.onSurfaceVariantSummary, spec)
    val onSurfaceVariantActions by animateColorAsState(target.onSurfaceVariantActions, spec)
    val outline by animateColorAsState(target.outline, spec)
    val dividerLine by animateColorAsState(target.dividerLine, spec)
    val surfaceContainer by animateColorAsState(target.surfaceContainer, spec)
    val onSurfaceContainer by animateColorAsState(target.onSurfaceContainer, spec)
    val onSurfaceContainerVariant by animateColorAsState(target.onSurfaceContainerVariant, spec)
    val surfaceContainerHigh by animateColorAsState(target.surfaceContainerHigh, spec)
    val onSurfaceContainerHigh by animateColorAsState(target.onSurfaceContainerHigh, spec)
    val surfaceContainerHighest by animateColorAsState(target.surfaceContainerHighest, spec)
    val onSurfaceContainerHighest by animateColorAsState(target.onSurfaceContainerHighest, spec)
    return target.copy(
        primary = primary,
        onPrimary = onPrimary,
        primaryContainer = primaryContainer,
        onPrimaryContainer = onPrimaryContainer,
        secondary = secondary,
        onSecondary = onSecondary,
        secondaryContainer = secondaryContainer,
        onSecondaryContainer = onSecondaryContainer,
        tertiaryContainer = tertiaryContainer,
        onTertiaryContainer = onTertiaryContainer,
        background = background,
        onBackground = onBackground,
        onBackgroundVariant = onBackgroundVariant,
        surface = surface,
        onSurface = onSurface,
        surfaceVariant = surfaceVariant,
        onSurfaceSecondary = onSurfaceSecondary,
        onSurfaceVariantSummary = onSurfaceVariantSummary,
        onSurfaceVariantActions = onSurfaceVariantActions,
        outline = outline,
        dividerLine = dividerLine,
        surfaceContainer = surfaceContainer,
        onSurfaceContainer = onSurfaceContainer,
        onSurfaceContainerVariant = onSurfaceContainerVariant,
        surfaceContainerHigh = surfaceContainerHigh,
        onSurfaceContainerHigh = onSurfaceContainerHigh,
        surfaceContainerHighest = surfaceContainerHighest,
        onSurfaceContainerHighest = onSurfaceContainerHighest,
    )
}

@Composable
fun AdaptiveCard(
    modifier: Modifier = Modifier,
    cornerRadius: Dp = CardDefaults.CornerRadius,
    insideMargin: PaddingValues = PaddingValues(0.dp),
    colors: CardColors = CardDefaults.defaultColors(),
    onClick: (() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val level = LocalGlassLevel.current
    val backdrop = LocalGlassBackdrop.current
    val isDark = LocalIsDarkTheme.current
    val hasCustomBg = LocalHasCustomBg.current
    val cardOpacity = LocalCardOpacity.current
    val cardBlur = LocalCardBlur.current
    when (level) {
        GlassLevel.Off -> {
            if (hasCustomBg && cardBlur > 0.5f && backdrop != null) {
                val shape = remember(cornerRadius) { GlassShape(cornerRadius) }
                val fill = colors.color.copy(alpha = cardOpacity)
                val panelMod = modifier
                    .glass(
                        backdrop = backdrop,
                        shape = shape,
                        style = GlassDefaults.style(isDark),
                        material = GlassMaterial(
                            blurRadius = cardBlur.dp,
                            first = GlassColorLayer(fill, GlassColorBlendMode.SrcOver)
                        ),
                        shading = false
                    )
                    .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
                Column(
                    modifier = panelMod.padding(insideMargin),
                    content = content
                )
            } else {
                val resolvedColors = if (hasCustomBg) {
                    CardDefaults.defaultColors(color = colors.color.copy(alpha = cardOpacity))
                } else colors
                if (onClick != null) {
                    Card(
                        modifier = modifier,
                        cornerRadius = cornerRadius,
                        insideMargin = insideMargin,
                        colors = resolvedColors,
                        onClick = onClick,
                        content = content
                    )
                } else {
                    Card(
                        modifier = modifier,
                        cornerRadius = cornerRadius,
                        insideMargin = insideMargin,
                        colors = resolvedColors,
                        content = content
                    )
                }
            }
        }
        GlassLevel.Standard, GlassLevel.Ultra -> {
            val alpha = if (hasCustomBg) cardOpacity else 0.90f
            if (hasCustomBg && cardBlur > 0.5f && backdrop != null) {
                val shape = remember(cornerRadius) { GlassShape(cornerRadius) }
                val fill = MiuixTheme.colorScheme.surfaceContainer.copy(alpha = alpha)
                val panelMod = modifier
                    .glassPanel(
                        backdrop = backdrop,
                        shape = shape,
                        style = GlassDefaults.style(isDark),
                        material = GlassMaterial(
                            blurRadius = cardBlur.dp,
                            first = GlassColorLayer(fill, GlassColorBlendMode.SrcOver)
                        ),
                        stroke = GlassEdgeStrokes.forTheme(isDark),
                        shadow = GlassShadows.Regular,
                        shading = false
                    )
                    .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
                Column(
                    modifier = panelMod.padding(insideMargin),
                    content = content
                )
            } else {
                val stdColors = CardDefaults.defaultColors(
                    color = MiuixTheme.colorScheme.surfaceContainer.copy(alpha = alpha)
                )
                if (onClick != null) {
                    GlassCard(
                        modifier = modifier,
                        cornerRadius = cornerRadius,
                        insideMargin = insideMargin,
                        colors = stdColors,
                        onClick = onClick,
                        content = content
                    )
                } else {
                    GlassCard(
                        modifier = modifier,
                        cornerRadius = cornerRadius,
                        insideMargin = insideMargin,
                        colors = stdColors,
                        content = content
                    )
                }
            }
        }
    }
}

@Composable
fun AdaptiveTabRow(
    tabs: List<String>,
    selectedTabIndex: Int,
    onTabSelected: (Int) -> Unit,
    modifier: Modifier = Modifier,
    maxWidth: Dp = 240.dp,
) {
    val level = LocalGlassLevel.current
    val backdrop = LocalGlassBackdrop.current
    if (level == GlassLevel.Off || backdrop == null) {
        TabRowWithContour(
            tabs = tabs,
            selectedTabIndex = selectedTabIndex,
            onTabSelected = onTabSelected,
            maxWidth = maxWidth,
            modifier = modifier
        )
    } else {
        GlassSegmentedTabRow(
            tabs = tabs,
            selectedIndex = selectedTabIndex,
            onSelect = onTabSelected,
            backdrop = backdrop,
            modifier = modifier
        )
    }
}

@Composable
fun AdaptiveFab(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    size: Dp = 56.dp,
    containerColor: Color = MiuixTheme.colorScheme.primary,
    content: @Composable () -> Unit,
) {
    val level = LocalGlassLevel.current
    val backdrop = LocalGlassBackdrop.current
    if (level == GlassLevel.Off) {
        FloatingActionButton(
            onClick = onClick,
            modifier = modifier,
            minWidth = size,
            minHeight = size,
            containerColor = containerColor,
            content = content
        )
    } else {
        val baseMaterial = GlassTopAppBarDefaults.buttonMaterial()
        val fabMaterial = remember(baseMaterial, containerColor) {
            baseMaterial.copy(
                third = GlassColorLayer(
                    containerColor.copy(alpha = 0.90f),
                    GlassColorBlendMode.SrcOver
                )
            )
        }
        GlassFloatingActionButton(
            onClick = onClick,
            modifier = modifier,
            backdrop = backdrop,
            size = size,
            material = fabMaterial,
            fill = containerColor,
            content = content
        )
    }
}

@Composable
fun AdaptiveDropdown(
    items: List<String>,
    selectedIndex: Int,
    title: String,
    enabled: Boolean = true,
    summary: String? = null,
    onSelectedIndexChange: (Int) -> Unit,
) {
    val level = LocalGlassLevel.current
    val backdrop = LocalGlassBackdrop.current
    if (level == GlassLevel.Off) {
        OverlayDropdownPreference(
            items = items,
            selectedIndex = selectedIndex,
            title = title,
            summary = summary,
            enabled = enabled,
            onSelectedIndexChange = onSelectedIndexChange
        )
    } else {
        GlassDropdownPreference(
            items = items,
            selectedIndex = selectedIndex,
            title = title,
            backdrop = backdrop,
            summary = summary,
            enabled = enabled,
            onSelectedIndexChange = onSelectedIndexChange
        )
    }
}

@Composable
fun AdaptiveTextField(
    state: TextFieldState,
    label: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    lineLimits: TextFieldLineLimits = TextFieldLineLimits.SingleLine,
) {
    if (LocalGlassLevel.current == GlassLevel.Off) {
        TextField(
            state = state,
            label = label,
            modifier = modifier,
            enabled = enabled,
            lineLimits = lineLimits
        )
    } else {
        GlassTextField(
            state = state,
            label = label,
            modifier = modifier,
            enabled = enabled,
            lineLimits = lineLimits
        )
    }
}

@Composable
fun AdaptiveNavigationBar(
    items: List<Pair<String, ImageVector>>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
    backdropOverride: Backdrop? = null,
) {
    val level = LocalGlassLevel.current
    val backdrop = backdropOverride ?: LocalGlassBackdrop.current
    val hasCustomBg = LocalHasCustomBg.current
    val cardOpacity = LocalCardOpacity.current
    val activeColor = MiuixTheme.colorScheme.primary
    if (level == GlassLevel.Ultra && isMobile() && backdrop != null) {
        PlatformUltraNavigationBar(
            items = items,
            selectedIndex = selectedIndex,
            onSelect = onSelect,
            backdrop = backdrop,
            modifier = modifier
        )
    } else if (level != GlassLevel.Off && backdrop != null) {
        val glassItems = remember(items) {
            items.map { (label, icon) ->
                GlassNavigationItem(icon = icon, label = label)
            }
        }
        Box(
            modifier = modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp, vertical = 8.dp),
            contentAlignment = Alignment.Center
        ) {
            GlassNavigationBar(
                items = glassItems,
                selectedIndex = selectedIndex,
                onSelect = onSelect,
                backdrop = backdrop,
                selectedColor = activeColor,
                defaultWindowInsetsPadding = false
            )
        }
    } else {
        val itemColors = NavigationBarDefaults.navigationBarItemColors(
            selectedContentColor = activeColor
        )
        NavigationBar(
            modifier = modifier,
            color = if (hasCustomBg) MiuixTheme.colorScheme.surface.copy(alpha = cardOpacity) else MiuixTheme.colorScheme.surface,
            defaultWindowInsetsPadding = true
        ) {
            items.forEachIndexed { index, (label, icon) ->
                NavigationBarItem(
                    selected = selectedIndex == index,
                    onClick = { onSelect(index) },
                    icon = icon,
                    label = label,
                    colors = itemColors
                )
            }
        }
    }
}

@Composable
fun AdaptiveCascadingListPopup(
    show: Boolean,
    entries: List<DropdownEntry>,
    onDismissRequest: () -> Unit,
    alignment: PopupPositionProvider.Align = PopupPositionProvider.Align.Start,
    maxHeight: Dp? = null,
    anchorBounds: Rect = Rect.Zero,
    secondary: Boolean = false,
) {
    val level = LocalGlassLevel.current
    val backdrop = LocalGlassBackdrop.current
    val host = LocalGlassPopupHost.current
    val popupId = remember { Any() }
    val hasSubmenu = remember(entries) {
        entries.any { e -> e.items.any { !it.children.isNullOrEmpty() } }
    }
    val hAlign = when (alignment) {
        PopupPositionProvider.Align.End,
        PopupPositionProvider.Align.TopEnd,
        PopupPositionProvider.Align.BottomEnd -> Alignment.End
        else -> Alignment.Start
    }
    if (level == GlassLevel.Off || host == null) {
        WindowCascadingListPopup(
            show = show,
            entries = entries,
            onDismissRequest = onDismissRequest,
            alignment = alignment,
            maxHeight = maxHeight
        )
    } else if (hasSubmenu || secondary) {
        WindowCascadingListPopup(
            show = show,
            entries = entries,
            onDismissRequest = onDismissRequest,
            surface = glassSurface(
                backdrop = backdrop,
                visuals = GlassPopupDefaults.visuals()
            ),
            alignment = alignment,
            enableWindowDim = false,
            maxHeight = maxHeight
        )
    } else {
        LaunchedEffect(show, anchorBounds, entries, secondary) {
            if (show) {
                host.request = GlassPopupRequest(
                    id = popupId,
                    anchorBounds = anchorBounds,
                    entries = entries,
                    onDismissRequest = onDismissRequest,
                    horizontalAlignment = hAlign,
                    maxHeight = maxHeight,
                    secondary = secondary
                )
                host.show = true
            } else if (host.request?.id == popupId) {
                host.show = false
            }
        }
        DisposableEffect(Unit) {
            onDispose {
                if (host.request?.id == popupId) {
                    host.show = false
                }
            }
        }
    }
}
