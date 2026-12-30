package io.github.rishibhati.intermux.news

import com.bydel.client.BuildChannel
import com.bydel.client.Bydel
import com.bydel.client.BydelConfig
import com.bydel.client.BydelHttpClient
import com.bydel.client.BydelHttpException
import com.bydel.client.BydelHttpRequest
import com.bydel.client.BydelHttpResponse
import com.bydel.client.BydelStorage
import com.bydel.client.HttpMethod
import com.bydel.client.MemoryStorage
import com.bydel.client.ProjectConfig
import com.bydel.client.PromptState
import com.bydel.client.SubscribeParams
import com.bydel.client.SubscribeResult
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.security.MessageDigest
import java.time.Instant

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
    val cannotCancel: Boolean = false,
    val hasToken: Boolean = false,
    val unsubscribing: Boolean = false,
)

/**
 * Validates that responses on subscribe/status/config really came from Bydel before passing them
 * to the vendored client, so captive portals (`200 text/html`, `403 text/html`, `204`, `3xx`,
 * bad JSON) behave as transport errors and are queued cleanly instead of failing or faking success.
 */
private class SafeBydelHttp(private val inner: BydelHttpClient) : BydelHttpClient {
    override fun execute(request: BydelHttpRequest): BydelHttpResponse {
        val path = request.url.substringBefore('?')
        val response = inner.execute(request)
        val json = try { JSONObject(response.bodyText) } catch (e: Exception) { null }
        fun isValidErrorJson(): Boolean =
            json != null && json.opt("ok") == false && json.optString("error").isNotEmpty()
        if (path.endsWith("/v1/subscribe")) {
            val ok = when (response.status) {
                200 -> json != null && (
                    (json.opt("ok") == true && json.optString("next") in listOf("check_email", "done")) ||
                        isValidErrorJson()
                    )
                429, in 500..599 -> true
                in 400..499 -> isValidErrorJson()
                else -> false
            }
            if (!ok) throw IOException("not_bydel")
        } else if (path.endsWith("/v1/status") || path.endsWith("/v1/config")) {
            val ok = when (response.status) {
                200 -> json != null && json.opt("ok") == true
                429, in 500..599 -> true
                in 400..499 -> isValidErrorJson()
                else -> false
            }
            if (!ok) throw IOException("not_bydel")
        }
        return response
    }
}

private data class PendingUnsubscribe(
    val token: String,
    val emailTag: String?,
    val firstAt: Long,
    val nextAt: Long,
    val attempts: Int,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("token", token)
        .put("email_tag", emailTag ?: JSONObject.NULL)
        .put("first_at", firstAt)
        .put("next_at", nextAt)
        .put("attempts", attempts)

    companion object {
        fun fromJson(obj: JSONObject?): PendingUnsubscribe? {
            obj ?: return null
            val token = obj.optString("token", "").ifEmpty { return null }
            val emailTag = if (obj.isNull("email_tag")) null else obj.optString("email_tag", "").ifEmpty { null }
            return PendingUnsubscribe(
                token = token,
                emailTag = emailTag,
                firstAt = obj.optLong("first_at", 0L),
                nextAt = obj.optLong("next_at", 0L),
                attempts = obj.optInt("attempts", 0),
            )
        }
    }
}

private sealed class UnsubOutcome {
    object Confirmed : UnsubOutcome()
    object TokenRejected : UnsubOutcome()
    data class Retry(val retryAfterSecs: Long?) : UnsubOutcome()
}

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
    private val metaStore: BydelStorage = MemoryStorage(),
    private val clock: () -> Long = { System.currentTimeMillis() / 1000L },
) {
    private var client = client()

    /** A sign-up the app was closed on; [start] sends it. */
    private var interrupted = unfinished.get() as? Unfinished.SignUp

    init {
        healFutureClocks()
        // Preserve rule E across upgrades from builds that did not yet record `signed_up_once`.
        if (!signedUpOnce() && (
                client.state() == PromptState.PENDING ||
                    client.state() == PromptState.SUBSCRIBED ||
                    hasQueuedSubscribe() ||
                    saved().optBoolean("challenge_pending") ||
                    pendingUnsubscribe() != null
                )
        ) {
            setSignedUpOnce(true)
        }
        // Cancelled just before the app was closed: handle offline cancels right away; a server
        // unsubscribe runs from [start] so construction never touches the network.
        if (unfinished.get() == Unfinished.Cancel && pendingUnsubscribe() == null && unsubscribeToken() == null) cancel()
        // Asked last time and left without an answer: that was a "Maybe later".
        if (client.state() == PromptState.NOT_ASKED && saved().optInt("ask_count") > 0) client.prompt.later()
    }

    private fun client() = Bydel(
        BydelConfig(
            projectUrl = url,
            platform = "android",
            version = version,
            buildChannel = buildChannel(version),
            storage = storage,
            // No usage events: the server hears from this phone only about a sign-up.
            events = false,
            // Only an answer to the user's own tap may open the browser, not a sign-up sent at the start.
            openUrl = { if (interrupted == null) open(it) },
            http = SafeBydelHttp(http),
            clock = { clock() * 1000L },
        ),
    )

    private fun meta(): JSONObject = try { JSONObject(metaStore.get() ?: "{}") } catch (e: Exception) { JSONObject() }

    private fun saveMeta(obj: JSONObject) = metaStore.set(obj.toString())

    private fun signedUpOnce(): Boolean = meta().optBoolean("signed_up_once", false)

    private fun setSignedUpOnce(value: Boolean) {
        val m = meta()
        if (m.optBoolean("signed_up_once", false) == value) return
        m.put("signed_up_once", value)
        saveMeta(m)
    }

    private fun tokenTag(): String? {
        val m = meta()
        return if (m.isNull("token_tag")) null else m.optString("token_tag", "").ifEmpty { null }
    }

    private fun setTokenTag(tag: String?) {
        val m = meta()
        m.put("token_tag", tag ?: JSONObject.NULL)
        saveMeta(m)
    }

    private fun pendingUnsubscribe(): PendingUnsubscribe? =
        PendingUnsubscribe.fromJson(meta().optJSONObject("pending_unsubscribe"))

    private fun setPendingUnsubscribe(pending: PendingUnsubscribe?) {
        val m = meta()
        m.put("pending_unsubscribe", pending?.toJson() ?: JSONObject.NULL)
        saveMeta(m)
    }

    private fun addressTag(email: String): String {
        val normalized = "${client.installId()}:${email.trim().lowercase()}"
        val digest = MessageDigest.getInstance("SHA-256").digest(normalized.toByteArray(Charsets.UTF_8))
        return digest.joinToString("") { "%02x".format(it) }
    }

    private fun parseIsoUnix(s: String): Long? = try { Instant.parse(s).epochSecond } catch (e: Exception) { null }

    private fun formatIsoUnix(secs: Long): String = Instant.ofEpochSecond(secs).toString()

    /** A clock that jumped backwards must not stall queued sign-ups, sync, or pending unsubscribes. */
    private fun healFutureClocks() {
        val now = clock()
        val limit = now + UNSUB_MAX_DELAY_SECS
        val pending = pendingUnsubscribe()
        if (pending != null) {
            val fixedFirst = if (pending.firstAt > now) now else pending.firstAt
            val fixedNext = if (pending.nextAt > limit) now else pending.nextAt
            if (fixedFirst != pending.firstAt || fixedNext != pending.nextAt) {
                setPendingUnsubscribe(pending.copy(firstAt = fixedFirst, nextAt = fixedNext))
            }
        }
        val s = saved()
        var changed = false
        val lastSync = s.optString("last_sync_at", "")
        if (lastSync.isNotEmpty() && (parseIsoUnix(lastSync) ?: 0L) > limit) {
            s.put("last_sync_at", formatIsoUnix(now))
            changed = true
        }
        val queue = s.optJSONArray("queue")
        if (queue != null) {
            for (i in 0 until queue.length()) {
                val item = queue.optJSONObject(i) ?: continue
                val nextRetry = item.optString("next_retry_at", "")
                if (nextRetry.isNotEmpty() && (parseIsoUnix(nextRetry) ?: 0L) > limit) {
                    item.put("next_retry_at", formatIsoUnix(now))
                    changed = true
                }
            }
        }
        if (changed) {
            storage.set(s.toString())
            client = client()
        }
    }

    /** The client's saved state (Bydel's client specification, "Schema v1 JSON Blob"). */
    private fun saved(): JSONObject = try { JSONObject(storage.get() ?: "{}") } catch (e: Exception) { JSONObject() }

    private fun nonEmptyToken(s: JSONObject): String? {
        val token = s.optString("signup_token", "")
        return token.takeIf { it.isNotEmpty() && !s.isNull("signup_token") }
    }

    private fun hasQueuedSubscribe(): Boolean {
        val queue = saved().optJSONArray("queue") ?: return false
        return (0 until queue.length()).any { queue.optJSONObject(it)?.optString("kind") == "subscribe" }
    }

    private fun stage(): Stage {
        if (interrupted != null) return Stage.QUEUED
        val saved = saved()
        val queue = saved.optJSONArray("queue")
        val queued = queue != null && (0 until queue.length()).any { queue.optJSONObject(it)?.optString("kind") == "subscribe" }
        if (queued) return Stage.QUEUED
        if (saved.optBoolean("challenge_pending")) return Stage.BROWSER
        return when (client.state()) {
            PromptState.SUBSCRIBED -> Stage.SUBSCRIBED
            PromptState.PENDING -> Stage.CONFIRM
            else -> Stage.OFF
        }
    }

    /**
     * True only when a waiting `pending_unsubscribe` belongs to the active sign-up (not a newer
     * sign-up B that has its own token or is queued/waiting for a browser check).
     */
    private fun pendingIsForActive(): Boolean {
        val pending = pendingUnsubscribe() ?: return false
        val s = saved()
        if (hasQueuedSubscribe() || s.optBoolean("challenge_pending")) return false
        val active = nonEmptyToken(s)
        return active == null || active == pending.token
    }

    private fun mayOfferWith(config: ProjectConfig?): Boolean {
        val s = saved()
        val askCount = s.optInt("ask_count", 0)
        val firstSeenAt = s.optString("first_seen_at", "").takeIf { !s.isNull("first_seen_at") && it.isNotEmpty() }
            ?.let { parseIsoUnix(it) }
        val deferredAt = s.optString("deferred_at", "").takeIf { !s.isNull("deferred_at") && it.isNotEmpty() }
            ?.let { parseIsoUnix(it) }
        return mayOffer(
            state = client.state(),
            askCount = askCount,
            firstSeenAt = firstSeenAt,
            deferredAt = deferredAt,
            signedUpOnce = signedUpOnce(),
            config = config,
            nowSecs = clock(),
        )
    }

    fun update(error: String? = null, cancelQueued: Boolean = false, cannotCancel: Boolean = false): NewsUpdate {
        val currentStage = stage()
        val unsubscribing = pendingIsForActive()
        val hasToken = !unsubscribing && unsubscribeToken() != null
        val cfg = client.config()
        // Without the list's settings nobody knows whether sign-up is open, so don't ask.
        return NewsUpdate(
            stage = currentStage,
            mayAsk = currentStage == Stage.OFF && cfg != null && mayOfferWith(cfg),
            error = error,
            cancelQueued = cancelQueued,
            cannotCancel = cannotCancel,
            hasToken = hasToken,
            unsubscribing = unsubscribing,
        )
    }

    /** The page that finishes a sign-up in the browser and links it to this phone. */
    fun signUpPage(): String = "$url/subscribe?from=app&install_id=${client.installId()}"

    /**
     * The server token for an active or pending sign-up that can be ended with `/v1/unsubscribe`.
     * Never returns an earlier sign-up's token while a newer attempt is queued or in a browser check.
     */
    private fun unsubscribeToken(): String? {
        val s = saved()
        if (hasQueuedSubscribe() || s.optBoolean("challenge_pending")) return null
        val active = client.state() == PromptState.PENDING || client.state() == PromptState.SUBSCRIBED
        if (!active) return null
        return nonEmptyToken(s)
    }

    /** Once per start, after the saved state is on screen: whatever is still open with the server. */
    fun start(): NewsUpdate {
        healFutureClocks()
        val wish = interrupted
        if (wish == null && pendingUnsubscribe() != null) {
            return flushUnsubscribe(force = false) ?: update()
        }
        if (unfinished.get() == Unfinished.Cancel) return cancel()
        if (wish == null) return if (stage() == Stage.OFF) update() else refresh(force = false)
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
        healFutureClocks()
        if (pendingUnsubscribe() != null) {
            val res = flushUnsubscribe(force = force)
            if (pendingUnsubscribe() != null) return res ?: update()
            if (res != null && (res.cannotCancel || stage() == Stage.OFF)) return res
        } else if (unfinished.get() == Unfinished.Cancel) {
            return if (unsubscribeToken() != null) cancel() else update()
        }
        if (force || !pointless()) client.sync(force)
        return update()
    }

    /** Not signed up and no card can come right now: the server has nothing to tell. */
    private fun pointless(): Boolean {
        if (stage() != Stage.OFF || pendingUnsubscribe() != null) return false
        val cfg = client.config()?.takeIf { it.project.publicSignup }
        return !mayOfferWith(cfg)
    }

    fun shown(): NewsUpdate { client.prompt.shown(); return update() }

    fun later(): NewsUpdate { client.prompt.later(); return update() }

    fun never(): NewsUpdate { client.prompt.never(); return update() }

    fun subscribe(email: String, name: String): NewsUpdate = send(Unfinished.SignUp(email.trim(), name.trim()))

    private fun send(wish: Unfinished.SignUp): NewsUpdate = try {
        val tag = addressTag(wish.email)
        val pending = pendingUnsubscribe()
        if (pending != null) {
            val currentToken = nonEmptyToken(saved())
            if (pending.emailTag != null && pending.emailTag == tag && currentToken == pending.token) {
                // Same address and same sign-up: drop the waiting cancel and continue.
                setPendingUnsubscribe(null)
                unfinished.finish(Unfinished.Cancel)
            } else {
                // Different address (or untagged older build): try the old cancel first.
                flushUnsubscribe(force = true)
                val still = pendingUnsubscribe()
                if (still != null) {
                    // Strip the old token and reset state so the new subscribe starts from not_asked
                    // and never sends or restores A's state.
                    val s = saved()
                    if (nonEmptyToken(s) == still.token) {
                        s.put("signup_token", JSONObject.NULL)
                            .put("state", "not_asked")
                            .put("challenge_pending", false)
                            .put("pre_subscribe_state", JSONObject.NULL)
                        storage.set(s.toString())
                        client = client()
                    }
                    setTokenTag(null)
                }
            }
        }
        // Durable flag for rule E: saved before sending so offline queueing, crashes, cancels,
        // unsubscribes, or later refusals never bring the card back. Reverted only if refused
        // immediately while the form is open.
        val hadSignedUpOnce = signedUpOnce()
        if (!hadSignedUpOnce) setSignedUpOnce(true)
        val fromRestart = interrupted != null
        dropWaiting(clearChallenge = false)
        when (val result = client.prompt.subscribe(SubscribeParams(email = wish.email, name = wish.name.ifEmpty { null }))) {
            is SubscribeResult.Success -> {
                if (nonEmptyToken(saved()) != null) setTokenTag(tag)
                update()
            }
            SubscribeResult.Queued -> update()
            // The client has opened the page itself, and only if it is the project's own.
            is SubscribeResult.ChallengeRequired -> {
                if (result.challengeUrl == null && !fromRestart && !hadSignedUpOnce) setSignedUpOnce(false)
                update(if (result.challengeUrl == null) NewsRules.explain("") else null)
            }
            is SubscribeResult.Error -> {
                if (!fromRestart && !hadSignedUpOnce) setSignedUpOnce(false)
                update(NewsRules.explain(result.error))
            }
        }
    } finally {
        // Accepted, refused, or in the client's own queue.
        unfinished.finish(wish)
    }

    /**
     * Sends `POST /v1/unsubscribe` with the sign-up token.
     * Counts as confirmed ONLY for HTTP 200 with valid JSON `"ok": true`.
     */
    private fun sendUnsubscribe(token: String): UnsubOutcome {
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
            return UnsubOutcome.Retry(null)
        } catch (e: IOException) {
            return UnsubOutcome.Retry(null)
        }
        val json = try { JSONObject(response.bodyText) } catch (e: Exception) { null }
        if (response.status == 200) {
            return if (json != null && json.opt("ok") == true) {
                UnsubOutcome.Confirmed
            } else {
                UnsubOutcome.Retry(null)
            }
        }
        if (response.status == 429 || response.status >= 500) {
            return UnsubOutcome.Retry(parseRetryAfter(response))
        }
        val error = json?.optString("error") ?: ""
        return when (error) {
            "invalid_token", "invalid_body", "unknown_project" -> UnsubOutcome.TokenRejected
            "project_paused", "rate_limited" -> UnsubOutcome.Retry(parseRetryAfter(response))
            else -> UnsubOutcome.Retry(null)
        }
    }

    private fun parseRetryAfter(response: BydelHttpResponse): Long? {
        val raw = response.headers.entries.firstOrNull { it.key.equals("retry-after", ignoreCase = true) }?.value
            ?: return null
        val secs = raw.trim().toLongOrNull() ?: return null
        return secs.coerceIn(UNSUB_MIN_DELAY_SECS, UNSUB_MAX_DELAY_SECS)
    }

    private fun backoffDelay(attempts: Int, seed: Long): Long {
        val shift = attempts.coerceAtMost(11)
        val base = (UNSUB_MIN_DELAY_SECS shl shift).coerceAtMost(UNSUB_MAX_DELAY_SECS)
        val mixed = ((seed * 6364136223846793005L + attempts.toLong()) ushr 32)
        val bucket = ((mixed and 0x7fffffffL) % 301L)
        val factor = 850L + bucket
        return ((base * factor) / 1000L).coerceIn(UNSUB_MIN_DELAY_SECS, UNSUB_MAX_DELAY_SECS)
    }

    private fun flushUnsubscribe(force: Boolean): NewsUpdate? {
        val result = flushOneUnsubscribe(force) ?: return null
        if (pendingUnsubscribe() == null &&
            unfinished.get() == Unfinished.Cancel &&
            unsubscribeToken() != null
        ) {
            return queueAndFlushActiveUnsubscribe(force)
        }
        return result
    }

    private fun flushOneUnsubscribe(force: Boolean): NewsUpdate? {
        val now = clock()
        val pending = pendingUnsubscribe() ?: return null
        val firstAt = if (pending.firstAt > now) now else pending.firstAt
        val nextAt = if (pending.nextAt > now + UNSUB_MAX_DELAY_SECS) now else pending.nextAt
        val expired = now - firstAt >= UNSUB_MAX_AGE_SECS
        if (!force && !expired && now < nextAt) return null
        val keepIntent = unfinished.get() == Unfinished.Cancel &&
            unsubscribeToken()?.let { it != pending.token } == true
        return when (val outcome = sendUnsubscribe(pending.token)) {
            UnsubOutcome.Confirmed -> {
                finishConfirmedUnsubscribe(pending.token, keepIntent)
                update()
            }
            UnsubOutcome.TokenRejected -> {
                finishRejectedUnsubscribe(pending.token, keepIntent)
                update(cannotCancel = true)
            }
            is UnsubOutcome.Retry -> {
                if (expired) {
                    finishRejectedUnsubscribe(pending.token, keepIntent)
                    update(cannotCancel = true)
                } else {
                    val seed = firstAt xor pending.token.length.toLong()
                    val wait = outcome.retryAfterSecs ?: backoffDelay(pending.attempts, seed)
                    setPendingUnsubscribe(
                        pending.copy(
                            firstAt = firstAt,
                            nextAt = now + wait,
                            attempts = pending.attempts + 1,
                        ),
                    )
                    update(cancelQueued = true)
                }
            }
        }
    }

    private fun queueAndFlushActiveUnsubscribe(force: Boolean): NewsUpdate? {
        val token = unsubscribeToken() ?: return null
        val now = clock()
        setPendingUnsubscribe(
            PendingUnsubscribe(
                token = token,
                emailTag = tokenTag(),
                firstAt = now,
                nextAt = now,
                attempts = 0,
            ),
        )
        return flushOneUnsubscribe(force)
    }

    private fun finishConfirmedUnsubscribe(token: String, keepIntent: Boolean) {
        setPendingUnsubscribe(null)
        val s = saved()
        if (nonEmptyToken(s) == token) {
            setTokenTag(null)
            s.put("signup_token", JSONObject.NULL)
                .put("state", "not_asked")
                .put("challenge_pending", false)
            storage.set(s.toString())
            client = client()
            client.prompt.later()
        }
        if (!keepIntent) unfinished.finish(Unfinished.Cancel)
    }

    private fun finishRejectedUnsubscribe(token: String, keepIntent: Boolean) {
        setPendingUnsubscribe(null)
        val s = saved()
        if (nonEmptyToken(s) == token) {
            setTokenTag(null)
            // Keep the stage (CONFIRM / SUBSCRIBED) so the user isn't misled into thinking it ended.
            s.put("signup_token", JSONObject.NULL)
            storage.set(s.toString())
            client = client()
        }
        if (!keepIntent) unfinished.finish(Unfinished.Cancel)
    }

    /**
     * Ends a sign-up that is not complete, address included, and sends `POST /v1/unsubscribe` only
     * when the active (non-queued, non-challenge) sign-up has a token. If offline or the server
     * asks to retry, the pending unsubscribe and token stay saved.
     */
    fun cancel(): NewsUpdate {
        interrupted = null
        val pending = pendingUnsubscribe()
        if (pending != null) {
            if (hasQueuedSubscribe() || saved().optBoolean("challenge_pending")) {
                dropWaiting(clearChallenge = true)
            }
            val activeIsOther = unsubscribeToken()?.let { it != pending.token } == true
            val res = flushUnsubscribe(force = true) ?: update(cancelQueued = true)
            val stillWaiting = pendingUnsubscribe() != null || (activeIsOther && unsubscribeToken() != null)
            if (!stillWaiting) unfinished.finish(Unfinished.Cancel)
            return res
        }
        val newerAttempt = hasQueuedSubscribe() || saved().optBoolean("challenge_pending")
        if (newerAttempt) {
            dropWaiting(clearChallenge = true)
            // Whoever cancels has answered: don't bring the card back.
            if (stage() == Stage.OFF) client.prompt.later()
            unfinished.finish(Unfinished.Cancel)
            return update()
        }
        val token = unsubscribeToken()
        if (token != null) {
            val now = clock()
            setPendingUnsubscribe(
                PendingUnsubscribe(
                    token = token,
                    emailTag = tokenTag(),
                    firstAt = now,
                    nextAt = now,
                    attempts = 0,
                ),
            )
            return flushUnsubscribe(force = true) ?: update(cancelQueued = true)
        }
        dropWaiting(clearChallenge = true)
        // Whoever cancels has answered: don't bring the card back.
        if (stage() == Stage.OFF) client.prompt.later()
        unfinished.finish(Unfinished.Cancel)
        return update()
    }

    /** Takes a waiting sign-up that waits for the server or for the browser check out of the saved state. */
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
            val fallback = if (nonEmptyToken(saved) != null) "pending" else "not_asked"
            saved.put("queue", kept).put("state", before ?: fallback).put("pre_subscribe_state", JSONObject.NULL)
        }
        if (clearChallenge) saved.put("challenge_pending", false)
        storage.set(saved.toString())
        client = client()
    }

    companion object {
        const val UNSUB_MIN_DELAY_SECS = 60L
        const val UNSUB_MAX_DELAY_SECS = 24L * 60L * 60L
        const val UNSUB_MAX_AGE_SECS = 30L * 24L * 60L * 60L
        const val REMIND_AFTER = 3L * 24L * 60L * 60L
        const val MAX_ASKS = 2

        /**
         * Single source of truth for whether a newsletter card may be offered now.
         *
         * Pass `config = null` only when asking whether a `/v1/config` refresh could lead to an
         * offer (before the first fetch or while cached as closed).
         */
        fun mayOffer(
            state: PromptState,
            askCount: Int,
            firstSeenAt: Long?,
            deferredAt: Long?,
            signedUpOnce: Boolean,
            config: ProjectConfig?,
            nowSecs: Long,
        ): Boolean {
            if (signedUpOnce) return false
            if (state != PromptState.NOT_ASKED && state != PromptState.LATER) return false
            if (askCount >= MAX_ASKS) return false
            if (config != null) {
                if (!config.project.publicSignup) return false
                val maxAsks = config.promptPolicy.maxAsks
                if (maxAsks <= 0L || askCount.toLong() >= maxAsks) return false
            }
            return when (state) {
                PromptState.NOT_ASKED -> {
                    val waitDays = config?.promptPolicy?.firstAskAfterDays ?: 0L
                    if (waitDays <= 0L) {
                        true
                    } else {
                        firstSeenAt != null && nowSecs >= firstSeenAt && (nowSecs - firstSeenAt) / 86_400L >= waitDays
                    }
                }
                PromptState.LATER ->
                    deferredAt != null && nowSecs >= deferredAt && (nowSecs - deferredAt) >= REMIND_AFTER
                PromptState.NEVER, PromptState.PENDING, PromptState.SUBSCRIBED -> false
            }
        }

        fun buildChannel(version: String): BuildChannel =
            if (version.contains("-beta") || version.contains("-rc") || version.contains("-alpha")) {
                BuildChannel.BETA
            } else {
                BuildChannel.STABLE
            }
    }
}

/** What the screen shows of the sign-up. Changed on the main thread, by the desk's answers only. */
class NewsBoard {
    var stage = Stage.OFF
        private set
    var mayAsk = false
        private set
    var hasToken = false
        private set
    var unsubscribing = false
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
        val changed = update.stage != stage || update.hasToken != hasToken || update.unsubscribing != unsubscribing
        stage = update.stage
        mayAsk = update.mayAsk
        hasToken = update.hasToken
        unsubscribing = update.unsubscribing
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

    /** Status line shown after "Maybe later" (first or second time) or "Don't ask again". */
    const val DISMISSED_STATUS = "You can subscribe any time in Settings."

    /** InterMux has shown what it does, and no sign-up is in progress. */
    fun ready(opens: Int, routed: Boolean, stage: Stage): Boolean =
        opens >= FIRST_OPEN && routed && stage == Stage.OFF

    /** The routes page is free of anything else that wants attention, including an update notice. */
    fun quiet(onRoutes: Boolean, busy: Boolean, updateNotice: Boolean): Boolean =
        onRoutes && !busy && !updateNotice

    const val LOOK_MS = 30_000L
    private const val RETRY_MS = 15 * 60_000L

    /** Whether to ask the server about a sign-up now, [since] ms after the last time. */
    fun due(stage: Stage, moment: Moment, since: Long, unsubscribing: Boolean = false): Boolean = when {
        unsubscribing -> since >= if (moment == Moment.ARRIVED) LOOK_MS else RETRY_MS
        stage == Stage.OFF -> false
        // The client itself spaces the retries, and asks a subscriber's state once a day.
        stage == Stage.QUEUED -> since >= if (moment == Moment.ARRIVED) LOOK_MS else RETRY_MS
        stage == Stage.SUBSCRIBED -> moment == Moment.ARRIVED && since >= LOOK_MS
        stage == Stage.BROWSER || stage == Stage.CONFIRM -> moment != Moment.RUNNING && since >= LOOK_MS
        else -> false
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

    /**
     * Whether [line] asks for or waits on a sign-up step. Once the sign-up has moved on, such a line must not
     * stay beside the new state; a line about anything else does.
     */
    fun aboutStep(line: String?): Boolean = line != null &&
        (line.startsWith("Almost done. Confirm with the link") || line == accepted(Stage.BROWSER, "") || line == accepted(Stage.QUEUED, ""))

    /** What to say when a sign-up moved on by itself; the flag marks a problem. */
    fun news(before: Stage, now: Stage): Pair<String, Boolean>? = when {
        before == Stage.CONFIRM && now == Stage.SUBSCRIBED -> "You're subscribed to InterMux news." to false
        // It was saved, and the server asked for a check or turned it down later.
        before == Stage.QUEUED && now == Stage.BROWSER -> accepted(now, "") to false
        before == Stage.QUEUED && now == Stage.OFF -> "The sign-up you saved did not go through. Try again in Settings." to true
        else -> null
    }

    /** What to say when Cancel or Unsubscribe has answered. */
    fun cancelled(
        stage: Stage,
        cancelQueued: Boolean = false,
        cannotCancel: Boolean = false,
        wasSubscribed: Boolean = false,
    ): String = when {
        cannotCancel -> "InterMux couldn't cancel this sign-up. Use the unsubscribe link in any InterMux email."
        cancelQueued -> "Saved. InterMux will unsubscribe you when it can reach the server."
        stage == Stage.OFF && wasSubscribed -> "You're unsubscribed."
        stage == Stage.OFF -> "Sign-up cancelled."
        stage == Stage.QUEUED || stage == Stage.BROWSER -> "Could not cancel. Try again."
        stage == Stage.SUBSCRIBED -> "It was already sent. To unsubscribe, use the link in any of our emails."
        else -> "It was already sent. Ignore the email and you won't be signed up."
    }
}
