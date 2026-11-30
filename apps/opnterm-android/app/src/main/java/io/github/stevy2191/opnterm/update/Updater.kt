// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.update

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.widget.Toast
import androidx.core.content.edit
import io.github.stevy2191.opnterm.BuildConfig
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.AndroidUpdate
import uniffi.opnterm_mobile.androidUpdate
import uniffi.opnterm_mobile.verifyApk
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

sealed interface UpdateState {
    data object Idle : UpdateState
    data object Checking : UpdateState
    data object UpToDate : UpdateState
    data class Available(val update: AndroidUpdate) : UpdateState
    data class Downloading(val update: AndroidUpdate, val percent: Int) : UpdateState
    data class Failed(val message: String) : UpdateState
}

/**
 * Updates from GitHub Releases. The APK is installed only after the Rust
 * core has checked that the release's SHA256SUMS carries the release key's
 * signature and lists this exact file; Android then shows its Install
 * prompt (it always does outside the Play Store).
 */
class Updater(private val context: Context) {
    private val prefs = context.getSharedPreferences("updates", Context.MODE_PRIVATE)
    private val _state = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state: StateFlow<UpdateState> = _state.asStateFlow()

    /** Debug builds have their own app id and signing key: no updates. */
    val supported: Boolean get() = !BuildConfig.DEBUG

    /** At most once a day, unless `force`. */
    suspend fun check(force: Boolean) {
        if (!supported) return
        val last = prefs.getLong(KEY_LAST_CHECK, 0)
        if (!force && System.currentTimeMillis() - last < DAY_MS) return
        _state.value = UpdateState.Checking
        _state.value = try {
            val json = withContext(Dispatchers.IO) { getText(LATEST_RELEASE) }
            prefs.edit { putLong(KEY_LAST_CHECK, System.currentTimeMillis()) }
            androidUpdate(json, BuildConfig.VERSION_NAME)?.let { UpdateState.Available(it) } ?: UpdateState.UpToDate
        } catch (e: Exception) {
            if (force) UpdateState.Failed("Couldn't check for updates: ${e.message}") else UpdateState.Idle
        }
    }

    suspend fun install(update: AndroidUpdate) {
        try {
            val dir = File(context.cacheDir, "update").apply { deleteRecursively(); mkdirs() }
            val apk = File(dir, update.apkName)
            val sums = withContext(Dispatchers.IO) { getBytes(update.checksumsUrl) }
            val sig = withContext(Dispatchers.IO) { getText(update.checksumsSigUrl) }
            withContext(Dispatchers.IO) {
                download(update.apkUrl, apk) { _state.value = UpdateState.Downloading(update, it) }
            }
            withContext(Dispatchers.Default) {
                verifyApk(sums, sig, update.version, update.apkName, apk.absolutePath)
            }
            withContext(Dispatchers.IO) { startInstall(apk) }
            _state.value = UpdateState.Available(update)
        } catch (e: Exception) {
            _state.value = UpdateState.Failed("Update failed: ${e.message}")
        }
    }

    fun dismiss() {
        _state.value = UpdateState.Idle
    }

    private fun startInstall(apk: File) {
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(context.packageName)
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
                setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
        }
        val id = installer.createSession(params)
        installer.openSession(id).use { session ->
            session.openWrite("opnterm.apk", 0, apk.length()).use { out ->
                apk.inputStream().use { it.copyTo(out) }
                session.fsync(out)
            }
            val intent = Intent(context, InstallReceiver::class.java)
            val pending = PendingIntent.getBroadcast(
                context, id, intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
            )
            session.commit(pending.intentSender)
        }
    }

    private fun connection(url: String): HttpURLConnection =
        (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = 15_000
            readTimeout = 30_000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "OpnTerm-Android/${BuildConfig.VERSION_NAME}")
            setRequestProperty("Accept", "application/vnd.github+json, application/octet-stream")
        }

    private fun getBytes(url: String): ByteArray {
        val c = connection(url)
        try {
            if (c.responseCode !in 200..299) error("HTTP ${c.responseCode}")
            return c.inputStream.use { it.readBytes() }
        } finally {
            c.disconnect()
        }
    }

    private fun getText(url: String) = String(getBytes(url), Charsets.UTF_8)

    private fun download(url: String, to: File, progress: (Int) -> Unit) {
        val c = connection(url)
        try {
            if (c.responseCode !in 200..299) error("HTTP ${c.responseCode}")
            val total = c.contentLengthLong
            var done = 0L
            var shown = -1
            c.inputStream.use { input ->
                to.outputStream().use { out ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        done += n
                        val pct = if (total > 0) (done * 100 / total).toInt() else 0
                        if (pct != shown) {
                            shown = pct
                            progress(pct)
                        }
                    }
                }
            }
        } finally {
            c.disconnect()
        }
    }

    private companion object {
        const val LATEST_RELEASE = "https://api.github.com/repos/Stevy2191/OpnTerm/releases/latest"
        const val KEY_LAST_CHECK = "last_check"
        const val DAY_MS = 24 * 60 * 60 * 1000L
    }
}

/** Shows Android's Install prompt, or says why installing failed. */
class InstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                @Suppress("DEPRECATION")
                val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT) ?: return
                context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            PackageInstaller.STATUS_SUCCESS -> {}
            else -> {
                val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "unknown error"
                Toast.makeText(context, "OpnTerm update not installed: $message", Toast.LENGTH_LONG).show()
            }
        }
    }
}
