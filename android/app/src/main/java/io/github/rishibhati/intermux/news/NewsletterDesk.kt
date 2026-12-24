package io.github.rishibhati.intermux.news

import com.bydel.client.BuildChannel
import com.bydel.client.Bydel
import com.bydel.client.BydelConfig
import com.bydel.client.BydelHttpClient
import com.bydel.client.BydelStorage
import com.bydel.client.PromptState
import com.bydel.client.SubscribeParams
import com.bydel.client.SubscribeResult
import org.json.JSONObject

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
data class NewsUpdate(val stage: Stage, val mayAsk: Boolean, val error: String? = null)

/**
 * Bydel's client with the state it keeps, without Android so tests cover it. It blocks on the
 * network: [Newsletter] calls it from its own thread.
 */
class NewsletterDesk(
    private val url: String,
    private val version: String,
    private val storage: BydelStorage,
    private val http: BydelHttpClient,
    private val open: (String) -> Unit,
) {
    private var client = client()

    init {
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
            openUrl = open,
            http = http,
        ),
    )

    /** The client's saved state (Bydel's client specification, "Schema v1 JSON Blob"). */
    private fun saved(): JSONObject = try { JSONObject(storage.get() ?: "{}") } catch (e: Exception) { JSONObject() }

    private fun stage(): Stage {
        val saved = saved()
        val queue = saved.optJSONArray("queue")
        val queued = queue != null && (0 until queue.length()).any { queue.optJSONObject(it)?.optString("kind") == "subscribe" }
        return when (client.state()) {
            PromptState.SUBSCRIBED -> Stage.SUBSCRIBED
            PromptState.PENDING -> if (queued) Stage.QUEUED else Stage.CONFIRM
            else -> if (saved.optBoolean("challenge_pending")) Stage.BROWSER else Stage.OFF
        }
    }

    fun update(error: String? = null): NewsUpdate =
        // Without the list's settings nobody knows whether sign-up is open, so don't ask.
        NewsUpdate(stage(), client.config() != null && client.prompt.shouldAsk(true), error)

    fun refresh(force: Boolean): NewsUpdate {
        client.sync(force)
        return update()
    }

    fun shown(): NewsUpdate { client.prompt.shown(); return update() }

    fun later(): NewsUpdate { client.prompt.later(); return update() }

    fun never(): NewsUpdate { client.prompt.never(); return update() }

    fun subscribe(email: String, name: String): NewsUpdate {
        val params = SubscribeParams(email = email.trim(), name = name.trim().ifEmpty { null })
        return when (val result = client.prompt.subscribe(params)) {
            is SubscribeResult.Success, SubscribeResult.Queued -> update()
            // The client has opened the page itself, and only if it is the project's own.
            is SubscribeResult.ChallengeRequired -> update(if (result.challengeUrl == null) NewsRules.explain("") else null)
            is SubscribeResult.Error -> update(NewsRules.explain(result.error))
        }
    }

    /** Drops a sign-up that has not been sent yet, address included. */
    fun cancel(): NewsUpdate {
        val saved = saved()
        val queue = saved.optJSONArray("queue") ?: return update()
        val kept = org.json.JSONArray()
        for (i in 0 until queue.length()) {
            val item = queue.optJSONObject(i)
            if (item?.optString("kind") != "subscribe") kept.put(item)
        }
        if (kept.length() == queue.length()) return update()
        val before = saved.optString("pre_subscribe_state").takeIf { !saved.isNull("pre_subscribe_state") && it.isNotEmpty() }
        saved.put("queue", kept).put("state", before ?: "not_asked").put("pre_subscribe_state", JSONObject.NULL)
        storage.set(saved.toString())
        client = client()
        // Whoever cancels has answered: don't bring the card back.
        client.prompt.later()
        return update()
    }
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
}
