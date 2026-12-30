import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import top.yukonga.miuix.kmp.blur.Backdrop

expect fun isDesktop(): Boolean
expect fun isMobile(): Boolean
expect fun isMacOS(): Boolean
@Composable
expect fun PlatformBackHandler(enabled: Boolean, onBack: () -> Unit)
@Composable
expect fun PlatformUltraNavigationBar(
    items: List<Pair<String, ImageVector>>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    backdrop: Backdrop,
    modifier: Modifier = Modifier,
)
@Composable
expect fun PlatformSubpageHost(
    backStack: List<String>,
    onBack: () -> Unit,
    content: @Composable (String) -> Unit,
)
expect fun currentWindowLabel(): String
expect suspend fun invoke(cmd: String, args: JsonObject = emptyObject): JsonElement

expect suspend fun pickYaml(): JsonObject?
expect suspend fun pickImage(): JsonObject?
expect suspend fun pickPluginFile(): JsonObject?
expect suspend fun pickBackupFile(): String
expect fun downloadTextFile(filename: String, content: String)

expect fun readLocal(key: String): String
expect fun writeLocal(key: String, value: String): Boolean
expect fun newId(): String
expect fun nowEpochSeconds(): Double
expect fun formatDate(sec: Double): String
expect fun formatRelativeTime(sec: Double): String

expect suspend fun download(url: String): String
expect fun subscriptionLink(input: String): JsonObject
expect fun previewProfile(id: String, name: String, url: String, body: String): JsonObject

expect fun decodeBase64Image(base64: String): ImageBitmap?
expect suspend fun loadSvgFlag(code: String): ImageBitmap?
