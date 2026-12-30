package io.github.rishibhati.intermux.news

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import com.bydel.client.BydelAndroid
import com.bydel.client.BydelStorage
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
    /** The open window. All calls come on the main thread. */
    interface Screen {
        /** The saved state has been read, moments after the start and without the network. */
        fun newsReady()

        /** The sign-up moved on from [before] by itself, or a background unsubscribe stopped. */
        fun newsChanged(before: Stage, cannotCancel: Boolean = false)

        /** The answer to [subscribe]; [problem] is null when it was accepted. */
        fun newsAnswered(email: String, problem: String?)

        /** The answer to [cancel]. */
        fun newsCancelled(cancelQueued: Boolean = false, cannotCancel: Boolean = false, wasSubscribed: Boolean = false)
    }

    private val prefs = context.getSharedPreferences("newsletter", Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "intermux-news").apply { isDaemon = true } }
    private val url = projectUrl()
    private val version = (try { context.packageManager.getPackageInfo(context.packageName, 0).versionName } catch (e: Exception) { null })
        .orEmpty().substringBefore('+')

    private val unfinished = UnfinishedStore(saved("newsletter", "unfinished"))

    /** Used on [worker] only. */
    private val desk by lazy {
        NewsletterDesk(url, version, saved(SharedPreferencesStorage.DEFAULT_PREFS_NAME, SharedPreferencesStorage.DEFAULT_KEY),
            HttpUrlConnectionClient(TIMEOUT_MS, TIMEOUT_MS), unfinished, BydelAndroid.openChallengeUrl(context, url),
            metaStore = saved("newsletter", "meta"))
    }
    private val board = NewsBoard()
    val stage: Stage get() = board.stage
    val hasToken: Boolean get() = board.hasToken
    val unsubscribing: Boolean get() = board.unsubscribing

    /** Cancel was pressed and waits for a running request to end. */
    val cancelling: Boolean get() = board.cancelling

    /** The offer is on the routes page. */
    var card = false
        private set
    var sending = false
        private set

    /** What was typed and what is wrong with it, in memory only: closing the form or turning the phone loses neither. */
    var draftEmail = ""
    var draftName = ""
    var problem: String? = null

    var screen: Screen? = null
    private var askedServer = false
    // Opening Settings may look at once; a waiting sign-up has just been tried by [NewsletterDesk.start].
    private var checked = SystemClock.elapsedRealtime() - NewsRules.LOOK_MS
    private var signUpPage = "$url/subscribe"

    init {
        work({ screen?.newsReady() }) { it.update() }
        work { it.start() }
    }

    /**
     * Like the client's own storage, but on the disk before it returns: a wish may be forgotten
     * only when its outcome is safe.
     */
    private fun saved(file: String, key: String) = object : BydelStorage {
        private val prefs = context.getSharedPreferences(file, Context.MODE_PRIVATE)
        override fun get(): String? = prefs.getString(key, null)

        @SuppressLint("ApplySharedPref")
        override fun set(value: String) {
            prefs.edit().putString(key, value).commit()
        }
    }

    /** Runs [step] after the ones before it. With [done] the caller tells the screen itself. */
    private fun work(done: ((NewsUpdate) -> Unit)? = null, ofCancel: Boolean = false, step: (NewsletterDesk) -> NewsUpdate) {
        worker.execute {
            val update = try { step(desk) } catch (e: Exception) { null }
            val page = try { desk.signUpPage() } catch (e: Exception) { signUpPage }
            main.post {
                signUpPage = page
                val before = stage
                val answer = update ?: NewsUpdate(stage, false, NewsRules.explain(""))
                val bgCannotCancel = !ofCancel && answer.cannotCancel
                val changed = board.take(answer, ofCancel) || bgCannotCancel
                done?.invoke(answer)
                if (changed && !ofCancel) screen?.newsChanged(before, bgCannotCancel)
            }
        }
    }

    /** The user opened the app (not a turn of the phone). */
    @SuppressLint("ApplySharedPref")
    fun opened() {
        prefs.edit().putInt("opens", prefs.getInt("opens", 0) + 1).commit()
        // Left open last time without an answer: "Maybe later".
        if (card) later()
    }

    /** A route works, so the user has seen what InterMux does. */
    @SuppressLint("ApplySharedPref")
    fun routed() {
        if (!prefs.getBoolean("routed", false)) prefs.edit().putBoolean("routed", true).commit()
    }

    /** Puts the card on the routes page if this is the moment. Call only as the page appears. */
    @SuppressLint("ApplySharedPref")
    fun ask() {
        // Before the saved state is read nobody knows; [Screen.newsReady] follows at once.
        if (!board.known) return
        if (card || !NewsRules.ready(prefs.getInt("opens", 0), prefs.getBoolean("routed", false), stage, prefs.getString("asked", null), version)) return
        if (board.mayAsk) {
            card = true
            prefs.edit().putString("asked", NewsRules.release(version)).commit()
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
        board.answered()
        work(step = step)
    }

    fun subscribe(email: String, name: String) {
        if (sending) return
        sending = true
        problem = null
        val wish = Unfinished.SignUp(email.trim(), name.trim())
        unfinished.save(wish)
        work({ update ->
            sending = false
            problem = update.error
            if (update.error == null) {
                card = false
                draftEmail = ""
                draftName = ""
                checked = SystemClock.elapsedRealtime()
            }
            screen?.newsAnswered(wish.email, update.error)
        }) { it.subscribe(wish.email, wish.name) }
    }

    /** Remembered at once; it takes effect when a request already under way has ended. */
    fun cancel() {
        if (cancelling) return
        val wasSubscribed = stage == Stage.SUBSCRIBED
        unfinished.save(Unfinished.Cancel)
        board.cancel()
        work({ update -> screen?.newsCancelled(update.cancelQueued, update.cannotCancel, wasSubscribed) }, ofCancel = true) { it.cancel() }
    }

    /** News about a sign-up under way: a confirmation, or a retry of one saved offline. */
    fun check(moment: Moment) {
        val now = SystemClock.elapsedRealtime()
        if (!NewsRules.due(stage, moment, now - checked, unsubscribing)) return
        checked = now
        val force = NewsRules.force(stage)
        work { it.refresh(force) }
    }

    /** The page that finishes a sign-up in the browser. */
    fun openSignUp(from: Context): Boolean = openUrl(from, signUpPage)

    /** The public page that says how to change or leave. */
    fun openManage(from: Context): Boolean = openUrl(from, "$url/manage")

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
    }
}
