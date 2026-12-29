package com.bydel.client

/** Local prompt state returned by [Bydel.state]. */
enum class PromptState(val wireValue: String) {
    NOT_ASKED("not_asked"),
    LATER("later"),
    NEVER("never"),
    PENDING("pending"),
    SUBSCRIBED("subscribed");

    companion object {
        fun fromWire(value: String?): PromptState? = when (value) {
            "not_asked" -> NOT_ASKED
            "later" -> LATER
            "never" -> NEVER
            "pending" -> PENDING
            "subscribed" -> SUBSCRIBED
            else -> null
        }
    }
}

/** Next action returned on a successful subscription. */
enum class SubscribeNext(val wireValue: String) {
    CHECK_EMAIL("check_email"),
    DONE("done");

    companion object {
        fun fromWire(value: String?): SubscribeNext? = when (value) {
            "check_email" -> CHECK_EMAIL
            "done" -> DONE
            else -> null
        }
    }
}

/** Parameters for [Bydel.Prompt.subscribe]. */
data class SubscribeParams(
    val email: String,
    val name: String? = null,
    val channel: String? = null,
    val topics: List<String>? = null,
    val turnstileToken: String? = null,
)

/** Outcome of [Bydel.Prompt.subscribe]. */
sealed class SubscribeResult {
    /** Subscription accepted by the server (`next = check_email` or `done`). */
    data class Success(val next: SubscribeNext) : SubscribeResult()

    /** Offline or retryable error; queued for delivery on the next [Bydel.sync]. */
    data object Queued : SubscribeResult()

    /** Bot check required; open [challengeUrl] in a browser and call `sync(force = true)` later. */
    data class ChallengeRequired(val challengeUrl: String?) : SubscribeResult()

    /** Permanent rejection (e.g. `invalid_email`, `signup_closed`). */
    data class Error(val error: String, val retryAfter: Int? = null) : SubscribeResult()

    val isSuccess: Boolean get() = this is Success
    val isQueued: Boolean get() = this is Queued
}

/** Outcome of [Bydel.sync]. */
data class SyncResult(
    val ok: Boolean,
    val synced: Boolean,
    val flushed: Int,
    val remaining: Int,
    val error: String? = null,
)

internal enum class QueueKind(val wireValue: String) {
    EVENT("event"),
    SUBSCRIBE("subscribe");

    companion object {
        fun fromWire(value: String?): QueueKind? = when (value) {
            "event" -> EVENT
            "subscribe" -> SUBSCRIBE
            else -> null
        }
    }
}

internal data class QueueItem(
    val id: String,
    val kind: QueueKind,
    val payload: JsonValue.Obj,
    var attempts: Int,
    var nextRetryAt: String,
    val createdAt: String,
) {
    fun toJson(): JsonValue.Obj = jsonObjectOf(
        "id" to JsonValue.Str(id),
        "kind" to JsonValue.Str(kind.wireValue),
        "payload" to payload,
        "attempts" to JsonValue.Num.of(attempts),
        "next_retry_at" to JsonValue.Str(nextRetryAt),
        "created_at" to JsonValue.Str(createdAt),
    )

    companion object {
        fun fromJson(value: JsonValue, index: Int, nowIso: String): QueueItem? {
            val obj = value as? JsonValue.Obj ?: return null
            val kind = QueueKind.fromWire(obj.stringOrNull("kind")) ?: return null
            val payload = obj.objectOrNull("payload") ?: return null
            val id = obj.stringOrNull("id")?.takeIf { it.isNotEmpty() } ?: "q-${index + 1}"
            val attempts = obj.intOrNull("attempts")?.coerceAtLeast(0) ?: 0
            val nextRetryAt = validIso(obj.stringOrNull("next_retry_at")) ?: nowIso
            val createdAt = validIso(obj.stringOrNull("created_at")) ?: nextRetryAt
            return QueueItem(
                id = id,
                kind = kind,
                payload = payload,
                attempts = attempts,
                nextRetryAt = nextRetryAt,
                createdAt = createdAt,
            )
        }
    }
}

internal class PersistedState(
    var schemaVersion: Int,
    var installId: String,
    var state: PromptState,
    var preSubscribeState: PromptState?,
    var challengePending: Boolean,
    var channel: String?,
    var firstSeenAt: String,
    var askCount: Int,
    var lastAskedAt: String?,
    var deferredAt: String?,
    var lastSyncAt: String?,
    var configEtag: String?,
    var config: ProjectConfig?,
    var signupToken: String?,
    val queue: MutableList<QueueItem>,
    private val futureExtraFields: Map<String, JsonValue> = emptyMap(),
) {
    fun hasQueuedSubscribe(): Boolean = queue.any { it.kind == QueueKind.SUBSCRIBE }

    fun toJsonString(): String {
        val map = LinkedHashMap<String, JsonValue>()
        for ((k, v) in futureExtraFields) {
            map[k] = v
        }
        map["schema_version"] = JsonValue.Num.of(schemaVersion)
        map["install_id"] = JsonValue.Str(installId)
        map["state"] = JsonValue.Str(state.wireValue)
        map["pre_subscribe_state"] = jsonStringOrNull(preSubscribeState?.wireValue)
        map["challenge_pending"] = JsonValue.Bool(challengePending)
        map["channel"] = jsonStringOrNull(channel)
        map["first_seen_at"] = JsonValue.Str(firstSeenAt)
        map["ask_count"] = JsonValue.Num.of(askCount)
        map["last_asked_at"] = jsonStringOrNull(lastAskedAt)
        map["deferred_at"] = jsonStringOrNull(deferredAt)
        map["last_sync_at"] = jsonStringOrNull(lastSyncAt)
        map["config_etag"] = jsonStringOrNull(configEtag)
        map["config"] = config?.toJson() ?: JsonValue.Null
        map["signup_token"] = jsonStringOrNull(signupToken)
        map["queue"] = JsonValue.Arr(queue.map { it.toJson() })
        return JsonValue.Obj(map).toJsonString()
    }

    companion object {
        private const val SCHEMA_VERSION = 1

        fun fresh(installId: String, nowIso: String): PersistedState = PersistedState(
            schemaVersion = SCHEMA_VERSION,
            installId = installId,
            state = PromptState.NOT_ASKED,
            preSubscribeState = null,
            challengePending = false,
            channel = null,
            firstSeenAt = nowIso,
            askCount = 0,
            lastAskedAt = null,
            deferredAt = null,
            lastSyncAt = null,
            configEtag = null,
            config = null,
            signupToken = null,
            queue = ArrayList(),
        )

        fun parseAndMigrate(
            raw: String?,
            nowMs: Long,
            newInstallId: () -> String,
        ): Pair<PersistedState, Boolean> {
            val nowIso = Time.formatIso(nowMs)
            if (raw.isNullOrBlank()) {
                return fresh(newInstallId(), nowIso) to true
            }
            val parsed = JsonParser.parseObjectOrNull(raw)
                ?: return fresh(newInstallId(), nowIso) to true

            val rawVersion = parsed.intOrNull("schema_version") ?: 0
            val isFuture = rawVersion > SCHEMA_VERSION
            val isLegacy = rawVersion < SCHEMA_VERSION

            val rawInstallId = parsed.stringOrNull("install_id")
            val installId = if (rawInstallId != null && isValidInstallId(rawInstallId)) {
                rawInstallId
            } else {
                newInstallId()
            }

            val rawState = parsed.stringOrNull("state")
            val parsedState = PromptState.fromWire(rawState)
            val state = parsedState ?: PromptState.NOT_ASKED

            val preSubscribeState = PromptState.fromWire(parsed.stringOrNull("pre_subscribe_state"))
            val rawAskCount = parsed.intOrNull("ask_count")
            val askCount = when {
                rawAskCount != null && rawAskCount >= 0 -> rawAskCount
                state == PromptState.LATER -> 1
                else -> 0
            }

            val queue = parsed.arrayOrNull("queue")?.items
                ?.mapIndexedNotNull { idx, item -> QueueItem.fromJson(item, idx, nowIso) }
                ?.toMutableList()
                ?: ArrayList()

            val futureExtra = if (isFuture) {
                parsed.fields.filterKeys { it !in KNOWN_KEYS }
            } else {
                emptyMap()
            }

            val normalized = PersistedState(
                schemaVersion = if (isFuture) rawVersion else SCHEMA_VERSION,
                installId = installId,
                state = state,
                preSubscribeState = preSubscribeState,
                challengePending = parsed.boolOrNull("challenge_pending") ?: false,
                channel = parsed.stringOrNull("channel"),
                firstSeenAt = validIso(parsed.stringOrNull("first_seen_at")) ?: nowIso,
                askCount = askCount,
                lastAskedAt = validIso(parsed.stringOrNull("last_asked_at")),
                deferredAt = validIso(parsed.stringOrNull("deferred_at")),
                lastSyncAt = validIso(parsed.stringOrNull("last_sync_at")),
                configEtag = parsed.stringOrNull("config_etag"),
                config = parsed.objectOrNull("config")?.let { ProjectConfig.fromJson(it) },
                signupToken = parsed.stringOrNull("signup_token"),
                queue = queue,
                futureExtraFields = futureExtra,
            )

            val regeneratedInstallId = rawInstallId == null || rawInstallId != installId
            val shouldPersist = isLegacy || regeneratedInstallId || (isFuture && parsedState == null)
            return normalized to shouldPersist
        }

        fun isValidInstallId(value: String): Boolean {
            if (value.length !in 8..64) return false
            for (ch in value) {
                val ok = ch in 'a'..'z' || ch in 'A'..'Z' || ch in '0'..'9' || ch == '-'
                if (!ok) return false
            }
            return true
        }

        private val KNOWN_KEYS = setOf(
            "schema_version",
            "install_id",
            "state",
            "pre_subscribe_state",
            "challenge_pending",
            "channel",
            "first_seen_at",
            "ask_count",
            "last_asked_at",
            "deferred_at",
            "last_sync_at",
            "config_etag",
            "config",
            "signup_token",
            "queue",
        )
    }
}

private fun validIso(value: String?): String? {
    if (value == null) return null
    val ms = Time.parseIso(value) ?: return null
    return Time.formatIso(ms)
}
