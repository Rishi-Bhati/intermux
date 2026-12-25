package io.github.rishibhati.intermux.update

import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import io.github.rishibhati.intermux.AppLog
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/** What is remembered between runs. Times are Unix seconds. */
data class UpdateState(
    val checkOnOpen: Boolean = true,
    /** Null follows the running version. */
    val includeBeta: Boolean? = null,
    val lastTry: Long = 0,
    /** When the last answer came. */
    val lastCheck: Long = 0,
    val skipped: String = "",
    /** The last valid update file, as received; read as strictly as an answer from the network. */
    val manifest: String = "",
) {
    /** The newer version in the last answer, skipped or not. */
    fun found(current: String, sdk: Int): Update? =
        Rules.parse(manifest.toByteArray())?.let { Rules.pick(it, "android", current, includeBeta, sdk) }

    /** True when the app should say so by itself: not a skipped version, and only while the check on open is on. */
    fun announces(update: Update): Boolean = checkOnOpen && update.key != skipped

    /** A failure (null, or a file that breaks a rule) keeps the last answer; both count as today's check. */
    fun answered(answer: ByteArray?, now: Long): UpdateState =
        if (answer == null || Rules.parse(answer) == null) copy(lastTry = now)
        else copy(lastTry = now, lastCheck = now, manifest = String(answer))
}

/**
 * Update notices: asks GitHub for one public file when the app opens, at most once a day, and says so
 * when a newer InterMux is published. It never downloads or installs anything. InterMux is not among
 * the apps it routes, so the check uses the default network. Main thread only.
 */
class Updates(context: Context) {
    private val prefs = context.getSharedPreferences("updates", Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())

    /** The running version, for example "3.0.0-beta.2.1+a3". */
    val current: String = try {
        context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty()
    } catch (e: Exception) {
        ""
    }
    var state = load()
        private set
    var found: Update? = state.found(current, Build.VERSION.SDK_INT)
        private set
    var checking = false
        private set
    /** The last check since the app started got no usable answer. */
    var failed = false
        private set
    /** Called after a check started or ended, or a setting changed. */
    var onChange: (() -> Unit)? = null

    val notice: Update? get() = found?.takeIf { state.announces(it) }
    val includesBeta: Boolean get() = state.includeBeta ?: (Version.parse(current)?.first?.beta == true)

    private fun load(): UpdateState = try {
        UpdateState(
            prefs.getBoolean("check_on_open", true),
            if (prefs.contains("include_beta")) prefs.getBoolean("include_beta", false) else null,
            prefs.getLong("last_try", 0),
            prefs.getLong("last_check", 0),
            prefs.getString("skipped", null).orEmpty(),
            prefs.getString("manifest", null).orEmpty(),
        )
    } catch (e: ClassCastException) {
        UpdateState()
    }

    fun change(next: UpdateState) {
        state = next
        found = next.found(current, Build.VERSION.SDK_INT)
        prefs.edit().apply {
            putBoolean("check_on_open", next.checkOnOpen)
            next.includeBeta?.let { putBoolean("include_beta", it) }
            putLong("last_try", next.lastTry)
            putLong("last_check", next.lastCheck)
            putString("skipped", next.skipped)
            putString("manifest", next.manifest)
        }.apply()
        onChange?.invoke()
    }

    /** The check when the app comes to the front: at most once a day. */
    fun opened() {
        if (Rules.due(state.checkOnOpen, state.lastTry, now())) check()
    }

    /** Asks GitHub now. */
    fun check() {
        if (checking) return
        checking = true
        onChange?.invoke()
        thread(name = "intermux-updates", isDaemon = true) {
            val answer = fetch(MANIFEST_URL, TIMEOUT_MS)
            main.post {
                checking = false
                failed = answer == null || Rules.parse(answer) == null
                if (failed) AppLog.i("update check: no answer")
                change(state.answered(answer, now()))
            }
        }
    }

    companion object {
        private const val MANIFEST_URL = "https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/update.json"
        private const val TIMEOUT_MS = 5000

        fun now(): Long = System.currentTimeMillis() / 1000

        /** GETs the update file; null on anything but a plain, small 200 in time. */
        internal fun fetch(url: String, timeoutMs: Int): ByteArray? {
            val end = System.nanoTime() + timeoutMs * 1_000_000L
            var connection: HttpURLConnection? = null
            return try {
                connection = (URL(url).openConnection() as HttpURLConnection).apply {
                    connectTimeout = timeoutMs
                    readTimeout = timeoutMs
                    instanceFollowRedirects = false
                    useCaches = false
                    // The same words for everyone: no version, system or identifier.
                    setRequestProperty("User-Agent", "InterMux")
                    setRequestProperty("Accept", "*/*")
                    setRequestProperty("Accept-Encoding", "identity")
                }
                if (connection.responseCode != 200) return null
                val out = ByteArrayOutputStream()
                val part = ByteArray(4096)
                connection.inputStream.use { input ->
                    while (true) {
                        val n = input.read(part)
                        if (n < 0) return out.toByteArray()
                        out.write(part, 0, n)
                        // The read timeout alone would let a server send a byte at a time for ever.
                        if (out.size() > Rules.MAX_BYTES || System.nanoTime() > end) return null
                    }
                }
                @Suppress("UNREACHABLE_CODE") null
            } catch (e: Exception) {
                // Not only IOException: a strange answer must not end the app from this thread.
                null
            } finally {
                connection?.disconnect()
            }
        }
    }
}
