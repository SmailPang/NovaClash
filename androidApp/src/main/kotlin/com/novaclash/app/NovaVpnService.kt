package com.novaclash.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import android.system.OsConstants
import android.util.Log
import com.novaclash.android.AndroidBackend
import java.io.BufferedReader
import java.io.File
import java.io.FileDescriptor
import java.io.InputStreamReader
import java.nio.charset.StandardCharsets

class NovaVpnService : VpnService() {

    companion object {
        private const val TAG = "NovaVpnService"
        const val ACTION_START = "com.novaclash.app.action.VPN_START"
        const val ACTION_STOP = "com.novaclash.app.action.VPN_STOP"
        const val EXTRA_CONFIG_PATH = "config_path"
        const val EXTRA_DATA_DIR = "data_dir"

        private const val CHANNEL_ID = "novaclash_vpn"
        private const val NOTIFICATION_ID = 1001

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        private var startCallback: ((Result<Unit>) -> Unit)? = null

        fun registerStartCallback(callback: (Result<Unit>) -> Unit) {
            startCallback = callback
        }

        private fun completeStartCallback(result: Result<Unit>) {
            val cb = startCallback
            startCallback = null
            cb?.invoke(result)
        }
    }

    private var tunInterface: ParcelFileDescriptor? = null
    private var mihomoProcess: Process? = null
    private var logThread: Thread? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopVpnInternal(notifyBackend = false)
                stopSelf()
                return START_NOT_STICKY
            }

            ACTION_START -> {
                val configPath = intent.getStringExtra(EXTRA_CONFIG_PATH).orEmpty()
                val dataDir = intent.getStringExtra(EXTRA_DATA_DIR).orEmpty()
                startVpnInternal(configPath, dataDir)
                return START_STICKY
            }

            else -> return START_NOT_STICKY
        }
    }

    private fun startVpnInternal(configPath: String, dataDir: String) {
        try {
            stopVpnInternal(notifyBackend = false)
            ensureNotificationChannel()
            val notification = buildNotification()
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                startForeground(
                    NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
                )
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }

            val bin = File(applicationInfo.nativeLibraryDir, "libmihomo.so")
            check(bin.exists()) { "未找到内核文件 libmihomo.so" }
            check(configPath.isNotBlank() && dataDir.isNotBlank()) { "内核配置路径无效" }

            val builder = Builder()
                .setSession("NovaClash")
                .setMtu(9000)
                .addAddress("172.19.0.1", 30)
                .addRoute("0.0.0.0", 0)
                .addDnsServer("172.19.0.2")

            runCatching {
                builder.addAddress("fdfe:dcba:9876::1", 126)
                builder.addRoute("::", 0)
                builder.addDnsServer("fdfe:dcba:9876::2")
            }

            runCatching { builder.addDisallowedApplication(packageName) }

            val pfd = builder.establish() ?: error("无法建立系统 VPN 隧道")
            tunInterface = pfd

            val tunFd = pfd.fd
            clearCloseOnExec(pfd.fileDescriptor)
            AndroidBackend.injectTunFdIntoConfig(configPath, tunFd)

            val dataDirFile = File(dataDir).apply { mkdirs() }
            val process = ProcessBuilder(
                bin.absolutePath,
                "-d", dataDirFile.absolutePath,
                "-f", configPath
            ).apply {
                directory(dataDirFile)
                redirectErrorStream(true)
            }.start()

            mihomoProcess = process
            isRunning = true

            logThread = Thread {
                runCatching {
                    BufferedReader(InputStreamReader(process.inputStream, StandardCharsets.UTF_8)).use { reader ->
                        var line: String?
                        while (reader.readLine().also { line = it } != null) {
                            AndroidBackend.appendLogLine(line.orEmpty())
                        }
                    }
                }
            }.apply {
                isDaemon = true
                name = "mihomo-vpn-log"
                start()
            }

            completeStartCallback(Result.success(Unit))
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to start VPN", t)
            stopVpnInternal(notifyBackend = false)
            completeStartCallback(Result.failure(t))
            stopSelf()
        }
    }

    private fun clearCloseOnExec(fd: FileDescriptor) {
        runCatching {
            val osClass = Class.forName("android.system.Os")
            val fcntlInt = osClass.getMethod(
                "fcntlInt",
                FileDescriptor::class.java,
                Int::class.javaPrimitiveType,
                Int::class.javaPrimitiveType
            )
            fcntlInt.invoke(null, fd, OsConstants.F_SETFD, 0)
        }.onFailure {
            Log.w(TAG, "Unable to clear FD_CLOEXEC: ${it.message}")
        }
    }

    private fun stopVpnInternal(notifyBackend: Boolean) {
        isRunning = false
        val proc = mihomoProcess
        mihomoProcess = null
        if (proc != null) {
            runCatching { proc.destroy() }
            runCatching { if (proc.isAlive) proc.destroyForcibly() }
        }
        val pfd = tunInterface
        tunInterface = null
        if (pfd != null) {
            runCatching { pfd.close() }
        }
        logThread = null
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        if (notifyBackend) {
            AndroidBackend.onVpnStoppedExternally()
        }
    }

    override fun onRevoke() {
        super.onRevoke()
        stopVpnInternal(notifyBackend = true)
        stopSelf()
    }

    override fun onDestroy() {
        stopVpnInternal(notifyBackend = false)
        super.onDestroy()
    }

    private fun ensureNotificationChannel() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        if (manager.getNotificationChannel(CHANNEL_ID) == null) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "NovaClash VPN",
                NotificationManager.IMPORTANCE_LOW
            ).apply {
                description = "NovaClash 代理服务运行状态"
                setShowBadge(false)
            }
            manager.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val contentPendingIntent = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val stopIntent = Intent(this, NovaVpnService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPendingIntent = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_launcher)
            .setContentTitle("NovaClash 正在运行")
            .setContentText("代理隧道已连接")
            .setOngoing(true)
            .setContentIntent(contentPendingIntent)
            .addAction(
                Notification.Action.Builder(
                    null as android.graphics.drawable.Icon?,
                    "停止",
                    stopPendingIntent
                ).build()
            )
            .build()
    }
}
