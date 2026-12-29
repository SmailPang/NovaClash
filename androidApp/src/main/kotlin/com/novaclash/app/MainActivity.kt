package com.novaclash.app

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.remember
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import com.novaclash.android.AndroidActivityBridge
import com.novaclash.android.AndroidBackend
import com.novaclash.android.AndroidVpnController
import com.novaclash.android.createRootUiRenderer
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import java.nio.charset.StandardCharsets
import kotlin.coroutines.resume

class MainActivity : ComponentActivity() {

    private data class PendingVpnStart(
        val configPath: String,
        val dataDir: String,
        val onResult: (Result<Unit>) -> Unit,
    )

    private var pendingVpnStart: PendingVpnStart? = null
    private var pendingOpenDoc: CancellableContinuation<Uri?>? = null
    private var pendingCreateDoc: CancellableContinuation<Uri?>? = null

    private val vpnPermissionLauncher =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val pending = pendingVpnStart
            pendingVpnStart = null
            if (pending == null) return@registerForActivityResult
            if (result.resultCode == Activity.RESULT_OK) {
                launchVpnService(pending.configPath, pending.dataDir, pending.onResult)
            } else {
                pending.onResult(Result.failure(IllegalStateException("未授予 VPN 权限")))
            }
        }

    private val openDocumentLauncher =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            val cont = pendingOpenDoc
            pendingOpenDoc = null
            if (cont != null && cont.isActive) {
                cont.resume(uri)
            }
        }

    private val createDocumentLauncher =
        registerForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
            val cont = pendingCreateDoc
            pendingCreateDoc = null
            if (cont != null && cont.isActive) {
                cont.resume(uri)
            }
        }

    private val notificationPermissionLauncher =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { _ -> }

    private val vpnController = object : AndroidVpnController {
        override fun startVpn(configPath: String, dataDir: String, onResult: (Result<Unit>) -> Unit) {
            runOnUiThread {
                val prepareIntent = VpnService.prepare(this@MainActivity)
                if (prepareIntent != null) {
                    pendingVpnStart = PendingVpnStart(configPath, dataDir, onResult)
                    vpnPermissionLauncher.launch(prepareIntent)
                } else {
                    launchVpnService(configPath, dataDir, onResult)
                }
            }
        }

        override fun stopVpn() {
            runOnUiThread {
                val intent = Intent(this@MainActivity, NovaVpnService::class.java).apply {
                    action = NovaVpnService.ACTION_STOP
                }
                startService(intent)
            }
        }

        override fun isVpnRunning(): Boolean = NovaVpnService.isRunning
    }

    private val activityBridge = object : AndroidActivityBridge {
        override suspend fun pickDocument(mimeTypes: Array<String>): Pair<String, ByteArray>? {
            val uri = withContext(Dispatchers.Main.immediate) {
                suspendCancellableCoroutine<Uri?> { cont ->
                    pendingOpenDoc = cont
                    cont.invokeOnCancellation {
                        if (pendingOpenDoc === cont) pendingOpenDoc = null
                    }
                    openDocumentLauncher.launch(mimeTypes)
                }
            } ?: return null

            return withContext(Dispatchers.IO) {
                val name = resolveDisplayName(uri)
                val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() }
                    ?: return@withContext null
                name to bytes
            }
        }

        override suspend fun saveDocument(defaultName: String, content: String): Boolean {
            val uri = withContext(Dispatchers.Main.immediate) {
                suspendCancellableCoroutine<Uri?> { cont ->
                    pendingCreateDoc = cont
                    cont.invokeOnCancellation {
                        if (pendingCreateDoc === cont) pendingCreateDoc = null
                    }
                    createDocumentLauncher.launch(defaultName)
                }
            } ?: return false

            return withContext(Dispatchers.IO) {
                val bytes = content.toByteArray(StandardCharsets.UTF_8)
                runCatching {
                    val out = contentResolver.openOutputStream(uri, "wt")
                        ?: contentResolver.openOutputStream(uri)
                    if (out != null) {
                        out.use {
                            it.write(bytes)
                            it.flush()
                        }
                        true
                    } else {
                        contentResolver.openFileDescriptor(uri, "wt")?.use { pfd ->
                            java.io.FileOutputStream(pfd.fileDescriptor).use { fos ->
                                fos.write(bytes)
                                fos.flush()
                            }
                            true
                        } ?: false
                    }
                }.getOrDefault(false)
            }
        }

        override fun installApk(path: String): Boolean {
            val file = java.io.File(path)
            if (!file.exists()) return false
            return runCatching {
                val uri = FileProvider.getUriForFile(
                    this@MainActivity,
                    "${packageName}.fileprovider",
                    file
                )
                val intent = Intent(Intent.ACTION_VIEW).apply {
                    setDataAndType(uri, "application/vnd.android.package-archive")
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                startActivity(intent)
                true
            }.getOrDefault(false)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        requestNotificationPermissionIfNeeded()
        AndroidBackend.init(this, vpnController, activityBridge)

        setContent {
            val renderer = remember { createRootUiRenderer() }
            renderer.Content()
        }
    }

    private fun launchVpnService(
        configPath: String,
        dataDir: String,
        onResult: (Result<Unit>) -> Unit,
    ) {
        NovaVpnService.registerStartCallback(onResult)
        val intent = Intent(this, NovaVpnService::class.java).apply {
            action = NovaVpnService.ACTION_START
            putExtra(NovaVpnService.EXTRA_CONFIG_PATH, configPath)
            putExtra(NovaVpnService.EXTRA_DATA_DIR, dataDir)
        }
        ContextCompat.startForegroundService(this, intent)
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
    }

    private fun resolveDisplayName(uri: Uri): String {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (idx >= 0 && cursor.moveToFirst()) {
                val name = cursor.getString(idx)
                if (!name.isNullOrBlank()) return name
            }
        }
        return uri.lastPathSegment?.substringAfterLast('/')?.ifBlank { "file" } ?: "file"
    }
}
