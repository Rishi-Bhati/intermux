package io.github.rishibhati.intermux.news

import com.bydel.client.BuildChannel
import com.bydel.client.Bydel
import com.bydel.client.BydelConfig
import com.bydel.client.BydelHttpClient
import com.bydel.client.BydelHttpException
import com.bydel.client.BydelHttpRequest
import com.bydel.client.BydelStorage
import com.bydel.client.HttpMethod
import com.bydel.client.PromptState
import com.bydel.client.SubscribeParams
import com.bydel.client.SubscribeResult
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException

/** Where this phone's sign-up stands (desktop `newsletter.rs`). */
enum class Stage {
    /** Not subscribed. */
    OFF,

    /** Saved here; it goes out when the server can be reached. */
    QUEUED,

    /** The server wants a check in the browser first. */
    BROWSER,

    /** Waiting for the link in the confirmation email. */
    CONFIRM,
    SUBSCRIBED,
}

/** What the screen needs to know; [error] is the answer to a refused sign-up. */
data class NewsUpdate(
    val stage: Stage,
    val mayAsk: Boolean,
    val error: String? = null,
    val cancelQueued: Boolean = false,
)

/**
 * Bydel's client with the state it keeps, without Android so tests cover it. It blocks on the
 * network: [Newsletter] calls it from its own thread.
 */
class NewsletterDesk(
    private val url: String,
    private val version: String,
    private val storage: BydelStorage,
    private val http: BydelHttpClient,
    private val unfinished: UnfinishedStore,
    private val open: (String) -> Unit,
) {
    private var client = client()

    /** A sign-up the app was closed on; [start] sends it. */
    private var interrupted = unfinished.get() as? Unfinished.SignUp

    init {
        // Cancelled just before the app was closed: handle offline cancels right away; a server
        // unsubscribe runs from [start] so construction never touches the network.
        if (unfinished.get() == Unfinished.Cancel && unsubscribeToken() == null) cancel()
        // Asked last time and left without an answer: that was a "Maybe later".
        if (client.state() == PromptState.NOT_ASKED && saved().optInt("ask_count") > 0) client.prompt.later()
    }

    private fun client() = Bydel(
        BydelConfig(
            projectUrl = url,
            platform = "android",
            version = version,
            buildChannel = if (version.contains("-beta")) BuildChannel.BETA else BuildChannel.STABLE,
            storage = storage,
            // No usage events: the server hears from this phone only about a sign-up.
            events = false,
            // Only an answer to the user's own tap may open the browser, not a sign-up sent at the start.
            openUrl = { if (interrupted == null) open(it) },
            http = http,
        ),
    )

    /** The client's saved state (Bydel's client specification, "Schema v1 JSON Blob"). */
    private fun saved(): JSONObject = try { JSONObject(storage.get() ?: "{}") } catch (e: Exception) { JSONObject() }

    private fun stage(): Stage {
        if (interrupted != null) return Stage.QUEUED
        val saved = saved()
        val queue = saved.optJSONArray("queue")
        val queued = queue != null && (0 until queue.length()).any { queue.optJSONObject(it)?.optString("kind") == "subscribe" }
        return when (client.state()) {
            PromptState.SUBSCRIBED -> Stage.SUBSCRIBED
            PromptState.PENDING -> if (queued) Stage.QUEUED else Stage.CONFIRM
            else -> if (saved.optBoolean("challenge_pending")) Stage.BROWSER else Stage.OFF
        }
    }

    fun update(error: String? = null, cancelQueued: Boolean = false): NewsUpdate =
        // Without the list's settings nobody knows whether sign-up is open, so don't ask.
        NewsUpdate(stage(), client.config() != null && client.prompt.shouldAsk(true), error, cancelQueued)

    /** The page that finishes a sign-up in the browser and links it to this phone. */
    fun signUpPage(): String = "$url/subscribe?from=app&install_id=${client.installId()}"

    /** The server token for an active or pending sign-up that can be ended with `/v1/unsubscribe`. */
    private fun unsubscribeToken(): String? {
        val s = saved()
        val active = client.state() == PromptState.PENDING || client.state() == PromptState.SUBSCRIBED ||
            s.optBoolean("challenge_pending")
        if (!active) return null
        val token = s.optString("signup_token", "")
        return token.takeIf { it.isNotEmpty() && !s.isNull("signup_token") }
    }

    /** Once per start, after the saved state is on screen: whatever is still open with the server. */
    fun start(): NewsUpdate {
        if (unfinished.get() == Unfinished.Cancel) return cancel()
        val wish = interrupted ?: return if (stage() == Stage.OFF) update() else refresh(force = false)
        // Cancelled in the meantime: [cancel] is next.
        if (unfinished.get() != wish) {
            interrupted = null
            return update()
        }
        // It may have reached the client's queue already, and must not go out twice.
        dropWaiting()
        val answer = send(wish)
        interrupted = null
        return answer.copy(stage = stage())
    }

    fun refresh(force: Boolean): NewsUpdate {
        if (unfinished.get() == Unfinished.Cancel) {
            return if (unsubscribeToken() != null) cancel() else update()
        }
        if (force || !pointless()) client.sync(force)
        return update()
    }

    /** Not signed up and not to be asked: the server has nothing to tell. */
    private fun pointless(): Boolean = stage() == Stage.OFF &&
        (client.state() == PromptState.NEVER || client.config()?.project?.publicSignup == true && !client.prompt.shouldAsk(true))

    fun shown(): NewsUpdate { client.prompt.shown(); return update() }

    fun later(): NewsUpdate { client.prompt.later(); return update() }

    fun never(): NewsUpdate { client.prompt.never(); return update() }

    fun subscribe(email: String, name: String): NewsUpdate = send(Unfinished.SignUp(email.trim(), name.trim()))

    private fun send(wish: Unfinished.SignUp): NewsUpdate = try {
        when (val result = client.prompt.subscribe(SubscribeParams(email = wish.email, name = wish.name.ifEmpty { null }))) {
            is SubscribeResult.Success, SubscribeResult.Queued -> update()
            // The client has opened the page itself, and only if it is the project's own.
            is SubscribeResult.ChallengeRequired -> update(if (result.challengeUrl == null) NewsRules.explain("") else null)
            is SubscribeResult.Error -> update(NewsRules.explain(result.error))
        }
    } finally {
        // Accepted, refused, or in the client's own queue.
        unfinished.finish(wish)
    }

    /**
     * Sends `POST /v1/unsubscribe` with the sign-up token. Returns true when the server accepted it
     * or rejected the token permanently, false when it should be retried later.
     */
    private fun sendUnsubscribe(token: String): Boolean {
        val response = try {
            http.execute(
                BydelHttpRequest(
                    method = HttpMethod.POST,
                    url = "${url.trimEnd('/')}/v1/unsubscribe",
                    headers = mapOf(
                        "Content-Type" to "application/json",
                        "Accept" to "application/json",
                    ),
                    body = JSONObject().put("signup_token", token).toString(),
                ),
            )
        } catch (e: BydelHttpException) {
            return false
        } catch (e: IOException) {
            return false
        }
        if (response.status in 200..299) return true
        if (response.status == 429 || response.status >= 500) return false
        val error = try { JSONObject(response.bodyText).optString("error") } catch (e: Exception) { "" }
        return error == "invalid_token" || error == "invalid_body" || error == "unknown_project"
    }

    /**
     * Ends a sign-up that is not complete, address included, and sends `POST /v1/unsubscribe` when
     * a `signup_token` exists. If offline or the server asks to retry, the wish and token stay saved.
     */
    fun cancel(): NewsUpdate {
        interrupted = null
        dropWaiting(clearChallenge = false)
        val token = unsubscribeToken()
        if (token != null) {
            if (!sendUnsubscribe(token)) return update(cancelQueued = true)
            val s = saved()
            s.put("signup_token", JSONObject.NULL)
                .put("state", "not_asked")
                .put("challenge_pending", false)
            storage.set(s.toString())
            client = client()
            client.prompt.later()
            unfinished.finish(Unfinished.Cancel)
            return update()
        }
        dropWaiting(clearChallenge = true)
        // Whoever cancels has answered: don't bring the card back.
        if (stage() == Stage.OFF) client.prompt.later()
        unfinished.finish(Unfinished.Cancel)
        return update()
    }

    /** Takes a sign-up that waits for the server or for the browser check out of the saved state. */
    private fun dropWaiting(clearChallenge: Boolean = true) {
        val saved = saved()
        val queue = saved.optJSONArray("queue") ?: JSONArray()
        val kept = JSONArray()
        for (i in 0 until queue.length()) {
            val item = queue.optJSONObject(i)
            if (item?.optString("kind") != "subscribe") kept.put(item)
        }
        val queued = kept.length() < queue.length()
        val challenge = clearChallenge && saved.optBoolean("challenge_pending")
        if (!queued && !challenge) return
        if (queued) {
            val before = saved.optString("pre_subscribe_state").takeIf { !saved.isNull("pre_subscribe_state") && it.isNotEmpty() }
            saved.put("queue", kept).put("state", before ?: "not_asked").put("pre_subscribe_state", JSONObject.NULL)
        }
        if (clearChallenge) saved.put("challenge_pending", false)
        storage.set(saved.toString())
        client = client()
    }
}

/** What the screen shows of the sign-up. Changed on the main thread, by the desk's answers only. */
class NewsBoard {
    var stage = Stage.OFF
        private set
    var mayAsk = false
        private set

    /** The saved state has been read. */
    var known = false
        private set

    /** "Cancel sign-up" was pressed and has not answered yet. */
    var cancelling = false
        private set

    /** The card was answered. */
    fun answered() {
        mayAsk = false
    }

    fun cancel() {
        cancelling = true
    }

    /** Takes over an answer; true if the step changed. Until a cancel has answered, only its own answer counts. */
    fun take(update: NewsUpdate, ofCancel: Boolean = false): Boolean {
        if (cancelling && !ofCancel) return false
        val changed = update.stage != stage
        stage = update.stage
        mayAsk = update.mayAsk
        known = true
        cancelling = false
        return changed
    }
}

/** What the app is doing when it could look for news about a sign-up. */
enum class Moment {
    /** The user came (back) to the app. */
    ARRIVED,

    /** Settings opened, or is still open. */
    SETTINGS,

    /** The app is on screen, on another page. */
    RUNNING,
}

/** When InterMux may ask, and its words. The same as the desktop's. */
object NewsRules {
    /** The app asks from this opening on, never on the first ones. */
    const val FIRST_OPEN = 3

    /** "3.0" for 3.0.0-beta.2: the app asks at most once per such release. */
    fun release(version: String): String = version.split('.', '-', '+').take(2).joinToString(".")

    /** InterMux has shown what it does, and this release has not asked yet. */
    fun ready(opens: Int, routed: Boolean, stage: Stage, asked: String?, version: String): Boolean =
        opens >= FIRST_OPEN && routed && stage == Stage.OFF && asked != release(version)

    /** The routes page is free of anything else that wants attention, including an update notice. */
    fun quiet(onRoutes: Boolean, busy: Boolean, updateNotice: Boolean): Boolean =
        onRoutes && !busy && !updateNotice

    const val LOOK_MS = 30_000L
    private const val RETRY_MS = 15 * 60_000L

    /** Whether to ask the server about a sign-up now, [since] ms after the last time. */
    fun due(stage: Stage, moment: Moment, since: Long): Boolean = when (stage) {
        Stage.OFF -> false
        // The client itself spaces the retries, and asks a subscriber's state once a day.
        Stage.QUEUED -> since >= if (moment == Moment.ARRIVED) LOOK_MS else RETRY_MS
        Stage.SUBSCRIBED -> moment == Moment.ARRIVED && since >= LOOK_MS
        Stage.BROWSER, Stage.CONFIRM -> moment != Moment.RUNNING && since >= LOOK_MS
    }

    /** Only a step the user takes elsewhere is worth more than the client's daily look. */
    fun force(stage: Stage): Boolean = stage == Stage.BROWSER || stage == Stage.CONFIRM

    /** Catches slips before sending; the server decides. */
    fun plausibleEmail(text: String): Boolean {
        val t = text.trim()
        val host = t.substringAfter('@', "")
        return t.length <= 254 && t.none { it.isWhitespace() } && t.count { it == '@' } == 1 && !t.startsWith("@") &&
            host.contains('.') && host.split('.').all { it.isNotEmpty() }
    }

    fun explain(code: String): String = when (code) {
        "invalid_email" -> "Check the email address."
        "disposable_email" -> "This address can't be used here. Try another one."
        "signup_closed", "unknown_project", "not_found" -> "Sign-up isn't open right now. Try again later."
        else -> "Could not sign you up. Try again later."
    }

    /** What to say after a sign-up was accepted. */
    fun accepted(stage: Stage, email: String): String = when (stage) {
        Stage.QUEUED -> "Saved. InterMux will finish signing you up when it can reach the server."
        Stage.BROWSER -> "One more step: finish signing up in your browser."
        Stage.SUBSCRIBED -> "You're subscribed to InterMux news."
        else -> "Almost done. Confirm with the link we sent to $email."
    }

    /** What to say when a sign-up moved on by itself; the flag marks a problem. */
    fun news(before: Stage, now: Stage): Pair<String, Boolean>? = when {
        before == Stage.CONFIRM && now == Stage.SUBSCRIBED -> "You're subscribed to InterMux news." to false
        // It was saved, and the server asked for a check or turned it down later.
        before == Stage.QUEUED && now == Stage.BROWSER -> accepted(now, "") to false
        before == Stage.QUEUED && now == Stage.OFF -> "The sign-up you saved did not go through. Try again in Settings." to true
        else -> null
    }

    /** What to say when Cancel has answered. */
    fun cancelled(stage: Stage, cancelQueued: Boolean = false): String = when {
        cancelQueued -> "Saved. InterMux will unsubscribe you when it can reach the server."
        stage == Stage.OFF -> "Sign-up cancelled."
        stage == Stage.QUEUED || stage == Stage.BROWSER -> "Could not cancel. Try again."
        stage == Stage.SUBSCRIBED -> "It was already sent. To unsubscribe, use the link in any of our emails."
        else -> "It was already sent. Ignore the email and you won't be signed up."
    }
}
