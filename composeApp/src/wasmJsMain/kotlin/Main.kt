import androidx.compose.runtime.*
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.LocalFontFamilyResolver
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.window.ComposeViewport
import top.yukonga.miuix.kmp.theme.MiuixTheme
import webfont.installOnDemandWebFonts

@OptIn(ExperimentalComposeUiApi::class, InternalComposeApi::class)
fun main() {
    ComposeViewport(viewportContainerId = "composeApp", configure = { enableBrowserWindowInsets = true }) {
        val resolver = LocalFontFamilyResolver.current
        val scope = rememberCoroutineScope()
        val app = remember { ClashStore(scope) }
        var family by remember { mutableStateOf<FontFamily?>(null) }
        DisposableEffect(resolver, scope) {
            val handle = installOnDemandWebFonts(
                cssUrl = "./misans.css",
                resolver = resolver, scope = scope, onLatinFamilyLoaded = { family = it }
            )
            onDispose { handle.close() }
        }
        val base = MiuixTheme.textStyles
        val styles = remember(family, base) { family?.let { base.withFontFamily(it) } ?: base }
        NovaClashApp(app = app, textStyles = styles)
    }
}
