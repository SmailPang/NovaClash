import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFontFamilyResolver
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.window.ComposeViewport
import kotlinx.coroutines.delay
import top.yukonga.miuix.kmp.theme.MiuixTheme
import top.yukonga.miuix.kmp.theme.darkColorScheme
import top.yukonga.miuix.kmp.theme.lightColorScheme
import webfont.installOnDemandWebFonts

@OptIn(ExperimentalComposeUiApi::class, InternalComposeApi::class)
fun main() {
    ComposeViewport(viewportContainerId = "composeApp", configure = { enableBrowserWindowInsets = true }) {
        val resolver = LocalFontFamilyResolver.current
        val scope = rememberCoroutineScope()
        val app = remember { ClashStore(scope) }
        var family by remember { mutableStateOf<FontFamily?>(null) }
        var fontsReady by remember { mutableStateOf(false) }
        DisposableEffect(resolver, scope) {
            val handle = installOnDemandWebFonts(
                cssUrl = "./misans.css",
                resolver = resolver,
                scope = scope,
                onLatinFamilyLoaded = { family = it },
                onInitialFontsReady = { fontsReady = true }
            )
            onDispose { handle.close() }
        }
        LaunchedEffect(Unit) {
            delay(1800)
            fontsReady = true
        }
        val base = MiuixTheme.textStyles
        val styles = remember(family, base) { family?.let { base.withFontFamily(it) } ?: base }
        if (fontsReady) {
            NovaClashApp(app = app, textStyles = styles)
        } else {
            val dark = when (app.theme) {
                2 -> true
                1 -> false
                else -> isSystemInDarkTheme()
            }
            val bg = if (dark) darkColorScheme().background else lightColorScheme().background
            Box(Modifier.fillMaxSize().background(bg))
        }
    }
}
