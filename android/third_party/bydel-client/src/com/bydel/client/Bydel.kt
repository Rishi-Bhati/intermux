package com.bydel.client

import java.util.Locale
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToLong

/**
 * Bydel client for public API v1.
 *
 * Holds the rules of the in-app subscribe prompt so an app only draws its own
 * UI: ask once at a good moment, "Maybe later" with one re-ask, "Don't ask
 * again", offline queueing with exponential backoff, and anonymous funnel events.
 */
class Bydel(private val config: BydelConfig) {

    /** Prompt actions accessed via [Bydel.prompt]. */
    inner class Prompt internal constructor() {
        /**
         * Returns `true` iff [goodMoment] is `true`, public signup is enabled,
         * local state is `not_asked` or `later`, `ask_count < max_asks`, and the
         * policy timing window has elapsed.
         */
        fun shouldAsk(goodMoment: Boolean): Boolean = this@Bydel.shouldAskImpl(goodMoment)

        /** Records that the prompt was shown and enqueues `prompt_shown`. */
        fun shown() = this@Bydel.shownImpl()

        /** Records "Maybe later", transitions to `later`, and enqueues `prompt_deferred`. */
        fun later() = this@Bydel.laterImpl()

        /** Records "Don't ask again", transitions to `never`, and enqueues `prompt_never`. */
        fun never() = this@Bydel.neverImpl()

        /** Submits a subscription immediately, or queues it on retryable failure. */
        fun subscribe(params: SubscribeParams): SubscribeResult = this@Bydel.subscribeImpl(params)

        /** Convenience overload for [subscribe]. */
        fun subscribe(
            email: String,
            name: String? = null,
            channel: String? = null,
            topics: List<String>? = null,
            turnstileToken: String? = null,
        ): SubscribeResult = subscribe(
            SubscribeParams(
                email = email,
                name = name,
                channel = channel,
                topics = topics,
                turnstileToken = turnstileToken,
            ),
        )
    }

    private val normalizedProjectUrl: String = config.projectUrl.trim().trimEnd('/')
    private val stateLock = Any()

    /**
     * Held for a whole [sync] or subscribe, so a status reply can never be older than the latest sign-up.
     */
    private val networkLock = Any()
    private var data: PersistedState
    private var queueSeq: Long = 0L

    /** Prompt state machine actions. */
    val prompt: Prompt = Prompt()

    init {
        val nowMs = config.clock()
        val (loaded, shouldPersist) = PersistedState.parseAndMigrate(
            raw = config.storage.get(),
            nowMs = nowMs,
            newInstallId = config.uuid,
        )
        data = loaded
        if (shouldPersist) {
            persistLocked()
        }
    }

    /** Current local prompt state. */
    fun state(): PromptState = synchronized(stateLock) { data.state }

    /** Random UUID v4 install identifier stored on this device. */
    fun installId(): String = synchronized(stateLock) { data.installId }

    /** Cached project configuration from `GET /v1/config`, if fetched. */
    fun config(): ProjectConfig? = synchronized(stateLock) { data.config }

    /** Records that the user opened notification settings and enqueues `settings_opened`. */
    fun settingsOpened() {
        synchronized(stateLock) {
            if (!config.events) return
            enqueueEventLocked("settings_opened", Time.formatIso(config.clock()))
            persistLocked()
        }
    }

    /**
     * Flushes due queued items in FIFO order and refreshes `config` (plus
     * `status` when pending/subscribed/challenge_pending) at most once per 24h,
     * unless [force] is `true`.
     */
    fun sync(force: Boolean = false): SyncResult = synchronized(networkLock) {
        val now = config.clock()
        var flushed = 0
        var mutated = false
        // From before the flush: a sign-up sent there leaves its first status check to the next sync.
        val lastSyncMs = synchronized(stateLock) { Time.parseIso(data.lastSyncAt) }

        // 1. Flush eligible queued items in FIFO order.
        val snapshotIds = synchronized(stateLock) { data.queue.map { it.id } }
        for (itemId in snapshotIds) {
            val itemSnapshot = synchronized(stateLock) {
                val item = data.queue.firstOrNull { it.id == itemId } ?: return@synchronized null
                if (!force) {
                    val dueAt = Time.parseIso(item.nextRetryAt)
                    if (dueAt != null && now < dueAt) return@synchronized null
                }
                item.copy()
            } ?: continue

            val endpoint = if (itemSnapshot.kind == QueueKind.SUBSCRIBE) "/v1/subscribe" else "/v1/events"
            val payload = if (itemSnapshot.kind == QueueKind.SUBSCRIBE) {
                withSignupToken(itemSnapshot.payload)
            } else {
                itemSnapshot.payload
            }
            val result = postJson(endpoint, payload)
            val attemptNow = config.clock()

            synchronized(stateLock) {
                val idx = data.queue.indexOfFirst { it.id == itemId }
                if (idx == -1) return@synchronized
                val liveItem = data.queue[idx]

                val refused = result.body?.boolOrNull("ok") == false
                val isSubscribe = liveItem.kind == QueueKind.SUBSCRIBE
                // Not Bydel's reply, such as a network's login page: the sign-up has not arrived.
                val notBydel = isSubscribe && !result.networkError && result.status < 400 && !refused &&
                    (result.status !in 200..299 || SubscribeNext.fromWire(result.body?.stringOrNull("next")) == null)

                if (!result.networkError && result.status in 200..299 && !notBydel && !(isSubscribe && refused)) {
                    if (isSubscribe) {
                        data.queue.removeAt(idx)
                        flushed += 1
                        mutated = true
                        applySubscribeSuccessLocked(result.body, liveItem.payload.stringOrNull("channel"))
                        // Now, not after the refresh below: if the app is killed before that ends,
                        // the token is lost and the sign-up goes out a second time without it.
                        persistLocked()
                    } else {
                        data.queue.removeAt(idx)
                        flushed += 1
                        mutated = true
                    }
                    return@synchronized
                }

                if (result.networkError || notBydel || isRetryableStatus(result.status, result.body)) {
                    liveItem.attempts += 1
                    mutated = true
                    if (liveItem.attempts >= MAX_ATTEMPTS) {
                        data.queue.removeAt(idx)
                        if (liveItem.kind == QueueKind.SUBSCRIBE) {
                            revertOptimisticSubscribeLocked()
                        }
                    } else {
                        val retryAfter = if (result.networkError) {
                            null
                        } else {
                            parseRetryAfterSeconds(result.body, result.headers)
                        }
                        liveItem.nextRetryAt = Time.formatIso(attemptNow + computeBackoffMs(liveItem.attempts, retryAfter))
                    }
                    return@synchronized
                }

                // Refused, or a permanent 4xx (including challenge_required on queued subscribe): drop & revert.
                data.queue.removeAt(idx)
                mutated = true
                if (liveItem.kind == QueueKind.SUBSCRIBE) {
                    if (result.status == 403 && result.body?.stringOrNull("error") == "challenge_required") {
                        data.challengePending = true
                    }
                    revertOptimisticSubscribeLocked()
                }
            }
        }

        // 2. Daily refresh (config + conditional status).
        val refreshDue = force || lastSyncMs == null ||
            now - lastSyncMs >= SYNC_INTERVAL_MS || lastSyncMs - now > SYNC_INTERVAL_MS

        var synced = false
        var ok = true
        var error: String? = null

        if (refreshDue) {
            var configOk = false
            var statusOk = false

            val currentEtag = synchronized(stateLock) { data.configEtag }
            val cfgHeaders = LinkedHashMap<String, String>()
            cfgHeaders["Accept"] = "application/json"
            cfgHeaders["User-Agent"] = USER_AGENT
            if (config.origin != null) cfgHeaders["Origin"] = config.origin
            if (currentEtag != null) cfgHeaders["If-None-Match"] = currentEtag

            try {
                val res = config.http.execute(
                    BydelHttpRequest(
                        method = HttpMethod.GET,
                        url = "$normalizedProjectUrl/v1/config",
                        headers = cfgHeaders,
                    ),
                )
                when (res.status) {
                    200 -> {
                        val parsed = JsonParser.parseObjectOrNull(res.bodyText)
                        if (parsed != null && parsed.boolOrNull("ok") != false) {
                            val newConfig = ProjectConfig.fromJson(parsed)
                            val newEtag = res.header("etag")
                            synchronized(stateLock) {
                                data.config = newConfig
                                if (!newEtag.isNullOrEmpty()) {
                                    data.configEtag = newEtag
                                }
                            }
                            configOk = true
                            mutated = true
                        } else {
                            error = parsed?.stringOrNull("error") ?: "invalid_response"
                        }
                    }
                    304 -> {
                        val newEtag = res.header("etag")
                        if (!newEtag.isNullOrEmpty()) {
                            synchronized(stateLock) { data.configEtag = newEtag }
                            mutated = true
                        }
                        configOk = true
                    }
                    else -> {
                        val parsed = JsonParser.parseObjectOrNull(res.bodyText)
                        error = parsed?.stringOrNull("error") ?: "http_${res.status}"
                    }
                }
            } catch (err: Exception) {
                error = err.message ?: "network_error"
            }

            val (needsStatus, installIdSnapshot) = synchronized(stateLock) {
                val needed = data.state == PromptState.PENDING ||
                    data.state == PromptState.SUBSCRIBED ||
                    data.challengePending
                needed to data.installId
            }

            if (needsStatus) {
                val statusPayload = metaFields(
                    LinkedHashMap<String, JsonValue>().apply {
                        put("install_id", JsonValue.Str(installIdSnapshot))
                    },
                )
                val statusRes = postJson("/v1/status", JsonValue.Obj(statusPayload))
                if (!statusRes.networkError &&
                    statusRes.status == 200 &&
                    statusRes.body != null &&
                    statusRes.body.boolOrNull("ok") != false
                ) {
                    statusOk = true
                    mutated = true
                    synchronized(stateLock) {
                        reconcileStatusLocked(statusRes.body)
                    }
                } else if (!configOk) {
                    error = if (statusRes.networkError) {
                        statusRes.error
                    } else {
                        statusRes.body?.stringOrNull("error") ?: "http_${statusRes.status}"
                    }
                }
            }

            if (configOk || statusOk) {
                synchronized(stateLock) {
                    data.lastSyncAt = Time.formatIso(config.clock())
                }
                synced = true
                mutated = true
                error = null
            } else {
                ok = false
            }
        }

        val remaining = synchronized(stateLock) {
            if (mutated) {
                persistLocked()
            }
            data.queue.size
        }

        return SyncResult(
            ok = ok,
            synced = synced,
            flushed = flushed,
            remaining = remaining,
            error = error,
        )
    }

    /** Convenience alias for `sync(force = true)`. */
    fun syncForce(): SyncResult = sync(force = true)

    private fun shouldAskImpl(goodMoment: Boolean): Boolean {
        synchronized(stateLock) {
            if (!goodMoment) return false
            val cachedConfig = data.config
            if (cachedConfig != null && !cachedConfig.project.publicSignup) return false

            val state = data.state
            if (state != PromptState.NOT_ASKED && state != PromptState.LATER) return false

            val policy = cachedConfig?.promptPolicy ?: DEFAULT_POLICY
            if (data.askCount.toLong() >= policy.maxAsks) return false

            val now = config.clock()
            return when (state) {
                PromptState.NOT_ASKED -> {
                    if (policy.firstAskAfterDays <= 0L) true
                    else {
                        val firstSeen = Time.parseIso(data.firstSeenAt) ?: return false
                        now - firstSeen >= policy.firstAskAfterDays * DAY_MS
                    }
                }
                PromptState.LATER -> {
                    val deferredAt = Time.parseIso(data.deferredAt) ?: return false
                    if (now < deferredAt) false
                    else now - deferredAt >= policy.reaskAfterDays * DAY_MS
                }
                PromptState.NEVER, PromptState.PENDING, PromptState.SUBSCRIBED -> false
            }
        }
    }

    private fun shownImpl() {
        synchronized(stateLock) {
            if (data.state != PromptState.NOT_ASKED && data.state != PromptState.LATER) return
            val nowIso = Time.formatIso(config.clock())
            data.askCount += 1
            data.lastAskedAt = nowIso
            enqueueEventLocked("prompt_shown", nowIso)
            persistLocked()
        }
    }

    private fun laterImpl() {
        synchronized(stateLock) {
            if (data.state != PromptState.NOT_ASKED && data.state != PromptState.LATER) return
            val nowIso = Time.formatIso(config.clock())
            data.state = PromptState.LATER
            data.deferredAt = nowIso
            if (data.askCount == 0) {
                data.askCount = 1
            }
            enqueueEventLocked("prompt_deferred", nowIso)
            persistLocked()
        }
    }

    private fun neverImpl() {
        synchronized(stateLock) {
            if (data.state != PromptState.NOT_ASKED && data.state != PromptState.LATER) return
            data.state = PromptState.NEVER
            enqueueEventLocked("prompt_never", Time.formatIso(config.clock()))
            persistLocked()
        }
    }

    private fun subscribeImpl(params: SubscribeParams): SubscribeResult = synchronized(networkLock) {
        val email = normalizeEmail(params.email)
            ?: return SubscribeResult.Error(error = "invalid_email")

        val installIdSnapshot = synchronized(stateLock) { data.installId }
        val fields = LinkedHashMap<String, JsonValue>()
        fields["email"] = JsonValue.Str(email)
        fields["install_id"] = JsonValue.Str(installIdSnapshot)
        metaFields(fields)
        val trimmedName = params.name?.trim()?.takeIf { it.isNotEmpty() }
        if (trimmedName != null) fields["name"] = JsonValue.Str(trimmedName)
        if (params.channel != null) fields["channel"] = JsonValue.Str(params.channel)
        if (params.topics != null) {
            fields["topics"] = JsonValue.Arr(params.topics.map { JsonValue.Str(it) })
        }
        if (params.turnstileToken != null) {
            fields["turnstile_token"] = JsonValue.Str(params.turnstileToken)
        }
        val payload = JsonValue.Obj(fields)

        val res = postJson("/v1/subscribe", withSignupToken(payload))
        val now = config.clock()

        if (res.networkError || isRetryableStatus(res.status, res.body)) {
            val retryAfter = if (res.networkError) null else parseRetryAfterSeconds(res.body, res.headers)
            val delayMs = computeBackoffMs(1, retryAfter)
            synchronized(stateLock) {
                if (data.state != PromptState.PENDING) {
                    data.preSubscribeState = data.state
                }
                data.state = PromptState.PENDING
                if (params.channel != null) {
                    data.channel = params.channel
                }
                enqueueSubscribeLocked(payload, now, Time.formatIso(now + delayMs))
                persistLocked()
            }
            return SubscribeResult.Queued
        }

        if (res.status in 200..299 && res.body?.boolOrNull("ok") != false) {
            val nextWire = res.body?.stringOrNull("next")
            val next = SubscribeNext.fromWire(nextWire)
                ?: return SubscribeResult.Error(error = "invalid_response")
            synchronized(stateLock) {
                removeQueuedSubscribeLocked()
                applySubscribeSuccessLocked(res.body, params.channel)
                persistLocked()
            }
            return SubscribeResult.Success(next)
        }

        val errCode = res.body?.stringOrNull("error") ?: "http_${res.status}"
        if (res.status == 403 && errCode == "challenge_required") {
            val rawChallengeUrl = res.body?.stringOrNull("challenge_url")
            val challengeUrl = rawChallengeUrl?.takeIf { isSafeChallengeUrl(it, normalizedProjectUrl) }
            synchronized(stateLock) {
                data.challengePending = true
                persistLocked()
            }
            if (challengeUrl != null) {
                config.openUrl?.invoke(challengeUrl)
            }
            return SubscribeResult.ChallengeRequired(challengeUrl)
        }

        val retryAfter = parseRetryAfterSeconds(res.body, res.headers)
        return SubscribeResult.Error(error = errCode, retryAfter = retryAfter)
    }

    /**
     * Show the server the sign-up this install made before, so that signing up the same address again
     * keeps an existing subscription as it is. Added at the last moment: a queued sign-up may wait long.
     */
    private fun withSignupToken(payload: JsonValue.Obj): JsonValue.Obj {
        val token = synchronized(stateLock) { data.signupToken }
        if (token.isNullOrEmpty()) return payload
        return JsonValue.Obj(payload.fields + ("signup_token" to JsonValue.Str(token)))
    }

    private fun applySubscribeSuccessLocked(body: JsonValue.Obj?, channel: String?) {
        data.state = if (body?.stringOrNull("next") == "done") PromptState.SUBSCRIBED else PromptState.PENDING
        data.signupToken = body?.stringOrNull("signup_token")
        data.challengePending = false
        data.preSubscribeState = null
        // The server answers `check_email` for every address, also one that stays subscribed: the next
        // sync asks for the status instead of waiting a day.
        data.lastSyncAt = null
        if (channel != null) {
            data.channel = channel
        }
    }

    private fun revertOptimisticSubscribeLocked() {
        data.state = data.preSubscribeState ?: PromptState.NOT_ASKED
        data.preSubscribeState = null
    }

    private fun reconcileStatusLocked(body: JsonValue.Obj) {
        val serverState = body.stringOrNull("state")
        val hasChannel = body.fields.containsKey("channel")
        val serverChannel = body.stringOrNull("channel")

        // The stored token ended with its sign-up, or was replaced by one finished in the browser.
        if (serverState == "unsubscribed" ||
            serverState == "not_asked" ||
            (data.challengePending && (serverState == "pending" || serverState == "subscribed"))
        ) {
            data.signupToken = null
        }

        when (serverState) {
            "subscribed" -> {
                data.state = PromptState.SUBSCRIBED
                if (hasChannel) data.channel = serverChannel
                data.challengePending = false
                data.preSubscribeState = null
            }
            "pending" -> {
                if (data.state == PromptState.NOT_ASKED || data.state == PromptState.LATER) {
                    data.state = PromptState.PENDING
                    if (hasChannel) data.channel = serverChannel
                }
                data.challengePending = false
            }
            "unsubscribed" -> {
                data.state = PromptState.NEVER
                data.challengePending = false
                data.preSubscribeState = null
            }
            "not_asked" -> {
                // An open browser check outlives the earlier sign-up: keep asking until it is finished.
                if (data.state == PromptState.PENDING && !data.hasQueuedSubscribe()) {
                    data.state = PromptState.NOT_ASKED
                }
            }
        }

        val cachedConfig = data.config
        if (cachedConfig != null) {
            val updatedPolicy = body.objectOrNull("prompt_policy")?.let { PromptPolicy.fromJson(it) }
                ?: cachedConfig.promptPolicy
            val updatedChannels = body.arrayOrNull("channels")?.items
                ?.mapNotNull { it as? JsonValue.Obj }
                ?.map { Channel.fromJson(it) }
                ?: cachedConfig.channels
            val updatedTopics = body.arrayOrNull("topics")?.items
                ?.mapNotNull { it as? JsonValue.Obj }
                ?.map { Topic.fromJson(it) }
                ?: cachedConfig.topics
            data.config = cachedConfig.copy(
                promptPolicy = updatedPolicy,
                channels = updatedChannels,
                topics = updatedTopics,
            )
        }
    }

    private fun metaFields(fields: MutableMap<String, JsonValue>): MutableMap<String, JsonValue> {
        fields["platform"] = JsonValue.Str(config.platform)
        if (config.version != null) fields["version"] = JsonValue.Str(config.version)
        if (config.buildChannel != null) fields["build_channel"] = JsonValue.Str(config.buildChannel.wireValue)
        return fields
    }

    private fun nextQueueIdLocked(nowMs: Long): String {
        queueSeq += 1
        var candidate = "q-$nowMs-$queueSeq"
        while (data.queue.any { it.id == candidate }) {
            queueSeq += 1
            candidate = "q-$nowMs-$queueSeq"
        }
        return candidate
    }

    private fun enqueueEventLocked(eventName: String, nowIso: String) {
        if (!config.events) return
        if (data.queue.any { it.kind == QueueKind.EVENT && it.payload.stringOrNull("event") == eventName }) {
            return
        }
        val nowMs = config.clock()
        enforceQueueCapLocked()
        val payloadFields = LinkedHashMap<String, JsonValue>()
        payloadFields["install_id"] = JsonValue.Str(data.installId)
        payloadFields["event"] = JsonValue.Str(eventName)
        payloadFields["occurred_at"] = JsonValue.Str(nowIso)
        metaFields(payloadFields)

        data.queue.add(
            QueueItem(
                id = nextQueueIdLocked(nowMs),
                kind = QueueKind.EVENT,
                payload = JsonValue.Obj(payloadFields),
                attempts = 0,
                nextRetryAt = nowIso,
                createdAt = nowIso,
            ),
        )
    }

    private fun enqueueSubscribeLocked(payload: JsonValue.Obj, nowMs: Long, nextRetryAt: String) {
        removeQueuedSubscribeLocked()
        enforceQueueCapLocked()
        data.queue.add(
            QueueItem(
                id = nextQueueIdLocked(nowMs),
                kind = QueueKind.SUBSCRIBE,
                payload = payload,
                attempts = 1,
                nextRetryAt = nextRetryAt,
                createdAt = Time.formatIso(nowMs),
            ),
        )
    }

    private fun removeQueuedSubscribeLocked() {
        data.queue.removeAll { it.kind == QueueKind.SUBSCRIBE }
    }

    private fun enforceQueueCapLocked() {
        while (data.queue.size >= MAX_QUEUE_SIZE) {
            val eventIdx = data.queue.indexOfFirst { it.kind == QueueKind.EVENT }
            if (eventIdx != -1) {
                data.queue.removeAt(eventIdx)
            } else {
                break
            }
        }
    }

    internal fun computeBackoffMs(attempts: Int, retryAfterSeconds: Int?): Long {
        val exponent = (attempts - 1).coerceIn(0, 30)
        val baseMs = min(MAX_BACKOFF_MS, INITIAL_BACKOFF_MS * (1L shl exponent))
        val effectiveBase = if (retryAfterSeconds != null && retryAfterSeconds > 0) {
            min(MAX_BACKOFF_MS, max(baseMs, retryAfterSeconds.toLong() * 1_000L))
        } else {
            baseMs
        }
        val rawRand = config.rng()
        val rand = if (rawRand.isFinite()) rawRand.coerceIn(0.0, 1.0) else 0.5
        val jitterFactor = (1.0 - JITTER_RATIO) + (2.0 * JITTER_RATIO * rand)
        return (effectiveBase.toDouble() * jitterFactor).roundToLong()
    }

    /** Not a data class: its `toString()` would show the `signup_token` in [body]. */
    private class PostOutcome(
        val networkError: Boolean,
        val status: Int = 0,
        val headers: Map<String, String> = emptyMap(),
        val body: JsonValue.Obj? = null,
        val error: String = "",
    )

    private fun postJson(endpoint: String, payload: JsonValue.Obj): PostOutcome {
        val headers = LinkedHashMap<String, String>()
        headers["Accept"] = "application/json"
        headers["Content-Type"] = "application/json; charset=utf-8"
        headers["User-Agent"] = USER_AGENT
        if (config.origin != null) {
            headers["Origin"] = config.origin
        }

        return try {
            val res = config.http.execute(
                BydelHttpRequest(
                    method = HttpMethod.POST,
                    url = "$normalizedProjectUrl$endpoint",
                    headers = headers,
                    body = payload.toJsonString(),
                ),
            )
            PostOutcome(
                networkError = false,
                status = res.status,
                headers = res.headers,
                body = JsonParser.parseObjectOrNull(res.bodyText),
            )
        } catch (err: Exception) {
            PostOutcome(
                networkError = true,
                error = err.message ?: "network_error",
            )
        }
    }

    /**
     * A storage that fails (a full disk, say) must not turn a sign-up the server accepted into an error:
     * the state stays in memory and the next change tries again.
     */
    private fun persistLocked() {
        try {
            config.storage.set(data.toJsonString())
        } catch (_: Exception) {
            // See above.
        }
    }

    /** Fluent builder for Java and Kotlin callers. */
    class Builder {
        private var projectUrl: String = ""
        private var platform: String = "android"
        private var version: String? = null
        private var buildChannel: BuildChannel? = null
        private var storage: BydelStorage = MemoryStorage()
        private var events: Boolean = true
        private var openUrl: ((String) -> Unit)? = null
        private var http: BydelHttpClient = HttpUrlConnectionClient()
        private var clock: () -> Long = System::currentTimeMillis
        private var rng: () -> Double = DefaultRandom::nextDouble
        private var uuid: () -> String = DefaultRandom::generateUuidV4
        private var origin: String? = null

        fun projectUrl(projectUrl: String) = apply { this.projectUrl = projectUrl }
        fun platform(platform: String) = apply { this.platform = platform }
        fun version(version: String?) = apply { this.version = version }
        fun buildChannel(buildChannel: BuildChannel?) = apply { this.buildChannel = buildChannel }
        fun storage(storage: BydelStorage) = apply { this.storage = storage }
        fun events(events: Boolean) = apply { this.events = events }
        fun openUrl(openUrl: ((String) -> Unit)?) = apply { this.openUrl = openUrl }
        fun http(http: BydelHttpClient) = apply { this.http = http }
        fun clock(clock: () -> Long) = apply { this.clock = clock }
        fun rng(rng: () -> Double) = apply { this.rng = rng }
        fun uuid(uuid: () -> String) = apply { this.uuid = uuid }
        fun origin(origin: String?) = apply { this.origin = origin }

        fun buildConfig(): BydelConfig = BydelConfig(
            projectUrl = projectUrl,
            platform = platform,
            version = version,
            buildChannel = buildChannel,
            storage = storage,
            events = events,
            openUrl = openUrl,
            http = http,
            clock = clock,
            rng = rng,
            uuid = uuid,
            origin = origin,
        )

        fun build(): Bydel = Bydel(buildConfig())
    }

    companion object {
        const val VERSION: String = "0.1.0"
        internal const val USER_AGENT: String = "bydel-client-kotlin/$VERSION"

        internal const val DAY_MS: Long = 86_400_000L
        internal const val SYNC_INTERVAL_MS: Long = DAY_MS
        internal const val INITIAL_BACKOFF_MS: Long = 60_000L
        internal const val MAX_BACKOFF_MS: Long = DAY_MS
        internal const val MAX_ATTEMPTS: Int = 10
        internal const val JITTER_RATIO: Double = 0.2
        internal const val MAX_QUEUE_SIZE: Int = 50

        private val DEFAULT_POLICY = PromptPolicy()

        @JvmStatic
        fun builder(): Builder = Builder()

        private fun parseOrigin(raw: String): Triple<String, String, Int>? {
            val trimmed = raw.trim()
            if (trimmed.isEmpty() || trimmed.any { it.code < 0x20 || it == ' ' || it == '\\' }) return null
            val uri = try {
                java.net.URI(trimmed)
            } catch (_: Exception) {
                return null
            }
            if (uri.rawUserInfo != null || uri.rawAuthority?.contains('@') == true) return null
            val scheme = uri.scheme?.lowercase(Locale.ROOT) ?: return null
            if (scheme != "https" && scheme != "http") return null
            val host = uri.host?.lowercase(Locale.ROOT) ?: return null
            val port = when {
                uri.port > 0 -> uri.port
                uri.port == 0 -> return null
                scheme == "https" -> 443
                else -> 80
            }
            return Triple(scheme, host, port)
        }

        private fun isLoopbackHost(host: String): Boolean =
            host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "[::1]"

        /**
         * Validates that [raw] is a safe challenge URL for [projectUrl]:
         * no userinfo, same origin (scheme, host, effective port) as [projectUrl],
         * and `https` (or `http` only when the configured [projectUrl] is loopback).
         * When [projectUrl] is null (standalone helper without a configured origin),
         * enforces scheme safety (`https` or loopback `http`, no userinfo).
         */
        @JvmStatic
        @JvmOverloads
        fun isSafeChallengeUrl(raw: String, projectUrl: String? = null): Boolean {
            val target = parseOrigin(raw) ?: return false
            val (scheme, host, port) = target
            val schemeAllowed = scheme == "https" || (scheme == "http" && isLoopbackHost(host))
            if (!schemeAllowed) return false
            if (projectUrl != null) {
                val base = parseOrigin(projectUrl) ?: return false
                if (scheme != base.first || host != base.second || port != base.third) return false
            }
            return true
        }

        internal fun normalizeEmail(raw: String?): String? {
            if (raw == null || raw.contains('\r') || raw.contains('\n')) return null
            val trimmed = raw.trim().lowercase(Locale.ROOT)
            if (trimmed.isEmpty() || trimmed.length > 254) return null

            val atIndex = trimmed.indexOf('@')
            if (atIndex <= 0 || atIndex != trimmed.lastIndexOf('@')) return null

            val local = trimmed.substring(0, atIndex)
            val domain = trimmed.substring(atIndex + 1)
            if (local.isEmpty() || local.length > 64 || domain.isEmpty() || !domain.contains('.')) return null
            if (local.any { it.isWhitespace() }) return null

            for (ch in domain) {
                val ok = ch in 'a'..'z' || ch in '0'..'9' || ch == '.' || ch == '-'
                if (!ok) return null
            }
            val labels = domain.split('.')
            if (labels.any { it.isEmpty() || it.startsWith('-') || it.endsWith('-') }) return null

            return trimmed
        }

        private fun isRetryableStatus(status: Int, body: JsonValue.Obj?): Boolean {
            if (status == 429 || status >= 500) return true
            return when (body?.stringOrNull("error")) {
                "rate_limited",
                "too_many_requests",
                "project_paused",
                "service_unavailable",
                "server_error",
                -> true
                else -> false
            }
        }

        private fun parseRetryAfterSeconds(body: JsonValue.Obj?, headers: Map<String, String>): Int? {
            val fromBody = body?.doubleOrNull("retry_after")
            if (fromBody != null && fromBody.isFinite() && fromBody > 0.0) {
                return kotlin.math.ceil(fromBody).toInt()
            }
            val rawHeader = headers.entries
                .firstOrNull { it.key.equals("retry-after", ignoreCase = true) }
                ?.value
                ?.trim()
                ?: return null
            val parsed = rawHeader.toIntOrNull()
            return if (parsed != null && parsed > 0) parsed else null
        }
    }
}
