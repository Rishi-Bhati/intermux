package io.github.rishibhati.intermux.news

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import com.bydel.client.BydelAndroid
import com.bydel.client.HttpUrlConnectionClient
import com.bydel.client.SharedPreferencesStorage
import java.io.File
import java.util.concurrent.Executors

/**
 * The newsletter sign-up for the screen: state on the main thread, [NewsletterDesk] on its own.
 * Nothing is sent before the user signs up, except one request for whether sign-up is open when
 * the app is about to offer it.
 */
class Newsletter(private val context: Context) {
    private val prefs = context.getSharedPreferences("newsletter", Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "intermux-news").apply { isDaemon = true } }
    private val url = projectUrl()
    private val version = (try { context.packageManager.getPackageInfo(context.packageName, 0).versionName } catch (e: Exception) { null })
        .orEmpty().substringBefore('+')

    /** Used on [worker] only. */
    private val desk by lazy {
        NewsletterDesk(url, version, SharedPreferencesStorage(context), HttpUrlConnectionClient(TIMEOUT_MS, TIMEOUT_MS),
            BydelAndroid.openChallengeUrl(context, url))
    }

    var stage = Stage.OFF
        private set

    /** The offer is on the routes page. */
    var card = false
        private set
    var sending = false
        private set

    /** What was typed, in memory only, so turning the phone does not lose it. */
    var draftEmail = ""
    var draftName = ""

    /** Told the step before a change, or before the app learnt that it may ask; set while the screen is visible. */
    var onChange: ((before: Stage) -> Unit)? = null
    private var mayAsk = false
    private var askedServer = false
    private var checked = 0L

    init {
        work { it.update() }
    }

    private fun work(done: (NewsUpdate) -> Unit = {}, step: (NewsletterDesk) -> NewsUpdate) {
        worker.execute {
            val update = try { step(desk) } catch (e: Exception) { null }
            main.post {
                val before = stage
                val changed = update != null && (update.stage != stage || update.mayAsk && !mayAsk)
                if (update != null) {
                    stage = update.stage
                    mayAsk = update.mayAsk
                }
                done(update ?: NewsUpdate(stage, false, NewsRules.explain("")))
                if (changed) onChange?.invoke(before)
            }
        }
    }

    /** The user opened the app (not a turn of the phone). */
    fun opened() {
        prefs.edit().putInt("opens", prefs.getInt("opens", 0) + 1).apply()
        // Left open last time without an answer: "Maybe later".
        if (card) {
            card = false
            work { it.later() }
        }
    }

    /** A route works, so the user has seen what InterMux does. */
    fun routed() {
        if (!prefs.getBoolean("routed", false)) prefs.edit().putBoolean("routed", true).apply()
    }

    /** Puts the card on the routes page if this is the moment. Call only as the page appears. */
    fun ask() {
        if (card || !NewsRules.ready(prefs.getInt("opens", 0), prefs.getBoolean("routed", false), stage, prefs.getString("asked", null), version)) return
        if (mayAsk) {
            card = true
            prefs.edit().putString("asked", NewsRules.release(version)).apply()
            work { it.shown() }
        } else if (!askedServer) {
            // Is the list open? The answer counts the next time the page appears.
            askedServer = true
            work { it.refresh(force = false) }
        }
    }

    fun later() = dismiss { it.later() }

    fun never() = dismiss { it.never() }

    private fun dismiss(step: (NewsletterDesk) -> NewsUpdate) {
        card = false
        mayAsk = false
        work(step = step)
    }

    fun subscribe(email: String, name: String, done: (error: String?) -> Unit) {
        if (sending) return
        sending = true
        work({ update ->
            sending = false
            if (update.error == null) {
                card = false
                draftEmail = ""
                draftName = ""
                checked = SystemClock.elapsedRealtime()
            }
            done(update.error)
        }) { it.subscribe(email, name) }
    }

    fun cancel() {
        stage = Stage.OFF
        work { it.cancel() }
    }

    /** News about a sign-up under way: a confirmation, or a retry of one saved offline. */
    fun check() {
        val every = when (stage) {
            Stage.BROWSER, Stage.CONFIRM -> CHECK_MS
            Stage.QUEUED -> RETRY_MS
            else -> return
        }
        val now = SystemClock.elapsedRealtime()
        if (checked != 0L && now - checked < every) return
        checked = now
        // The client spaces the retries of a saved sign-up itself.
        val force = stage != Stage.QUEUED
        work { it.refresh(force) }
    }

    /** A public page of the list: "subscribe" (the form) or "manage" (how to change or leave). */
    fun openPage(from: Context, page: String): Boolean = openUrl(from, "$url/$page")

    fun openPrivacy(from: Context): Boolean = openUrl(from, PRIVACY_URL)

    private fun openUrl(from: Context, url: String): Boolean = try {
        from.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        true
    } catch (e: ActivityNotFoundException) {
        false
    }

    /** Debug builds only: `files/newsletter-url` points a test at another server. */
    private fun projectUrl(): String {
        if (context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) return PROJECT_URL
        val file = File(context.filesDir, "newsletter-url")
        return if (file.isFile) file.readText().trim() else PROJECT_URL
    }

    companion object {
        /**
         * The InterMux project on the mailing-list server. Installed copies keep calling this
         * address, so it must stay reachable once a release carries it.
         */
        const val PROJECT_URL = "https://bydel.rishi.website/p/intermux"

        /** What happens to an address, linked beside every form. */
        const val PRIVACY_URL = "https://intermux.me/privacy"
        private const val TIMEOUT_MS = 15_000
        private const val CHECK_MS = 30_000L
        private const val RETRY_MS = 60_000L
    }
}
