import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import com.novaclash.android.RootUiRenderer
import top.yukonga.miuix.kmp.theme.MiuixTheme

class AndroidRootRendererImpl : RootUiRenderer {
    @Composable
    override fun Content() {
        val scope = rememberCoroutineScope()
        val app = remember { ClashStore(scope) }
        NovaClashApp(app = app, textStyles = MiuixTheme.textStyles)
    }
}
