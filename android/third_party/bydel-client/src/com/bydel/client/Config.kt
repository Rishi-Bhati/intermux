package com.bydel.client

/** Observed build channel of the host application. */
enum class BuildChannel(val wireValue: String) {
    STABLE("stable"),
    BETA("beta"),
    UNKNOWN("unknown");

    companion object {
        fun fromWire(value: String?): BuildChannel? = when (value) {
            "stable" -> STABLE
            "beta" -> BETA
            "unknown" -> UNKNOWN
            else -> null
        }
    }
}

/** Prompt timing policy from `GET {project}/v1/config`. */
data class PromptPolicy(
    val firstAskAfterDays: Long = 0L,
    val reaskAfterDays: Long = 30L,
    val maxAsks: Long = 2L,
) {
    internal fun toJson(): JsonValue.Obj = jsonObjectOf(
        "first_ask_after_days" to JsonValue.Num.of(firstAskAfterDays),
        "reask_after_days" to JsonValue.Num.of(reaskAfterDays),
        "max_asks" to JsonValue.Num.of(maxAsks),
    )

    internal companion object {
        fun fromJson(obj: JsonValue.Obj?): PromptPolicy {
            if (obj == null) return PromptPolicy()
            return PromptPolicy(
                firstAskAfterDays = obj.longOrNull("first_ask_after_days") ?: 0L,
                reaskAfterDays = obj.longOrNull("reask_after_days") ?: 30L,
                maxAsks = obj.longOrNull("max_asks") ?: 2L,
            )
        }
    }
}

/** Public project brand settings. */
data class Brand(
    val wordmark: String = "",
    val accent: String = "",
    val logoUrl: String? = null,
    val siteUrl: String? = null,
    val privacyUrl: String? = null,
) {
    internal fun toJson(): JsonValue.Obj = jsonObjectOf(
        "wordmark" to JsonValue.Str(wordmark),
        "accent" to JsonValue.Str(accent),
        "logo_url" to jsonStringOrNull(logoUrl),
        "site_url" to jsonStringOrNull(siteUrl),
        "privacy_url" to jsonStringOrNull(privacyUrl),
    )

    internal companion object {
        fun fromJson(obj: JsonValue.Obj?): Brand {
            if (obj == null) return Brand()
            return Brand(
                wordmark = obj.stringOrNull("wordmark") ?: "",
                accent = obj.stringOrNull("accent") ?: "",
                logoUrl = obj.stringOrNull("logo_url"),
                siteUrl = obj.stringOrNull("site_url"),
                privacyUrl = obj.stringOrNull("privacy_url"),
            )
        }
    }
}

/** Public project identity. */
data class ProjectInfo(
    val id: String = "",
    val name: String = "",
    val publicSignup: Boolean = true,
    val brand: Brand = Brand(),
) {
    internal fun toJson(): JsonValue.Obj = jsonObjectOf(
        "id" to JsonValue.Str(id),
        "name" to JsonValue.Str(name),
        "public_signup" to JsonValue.Bool(publicSignup),
        "brand" to brand.toJson(),
    )

    internal companion object {
        fun fromJson(obj: JsonValue.Obj?): ProjectInfo {
            if (obj == null) return ProjectInfo()
            return ProjectInfo(
                id = obj.stringOrNull("id") ?: "",
                name = obj.stringOrNull("name") ?: "",
                publicSignup = obj.boolOrNull("public_signup") ?: true,
                brand = Brand.fromJson(obj.objectOrNull("brand")),
            )
        }
    }
}

/** A configured release channel. */
data class Channel(
    val id: String = "",
    val label: String = "",
    val includes: List<String> = emptyList(),
    val default: Boolean = false,
    val beta: Boolean = false,
) {
    internal fun toJson(): JsonValue.Obj = jsonObjectOf(
        "id" to JsonValue.Str(id),
        "label" to JsonValue.Str(label),
        "includes" to JsonValue.Arr(includes.map { JsonValue.Str(it) }),
        "default" to JsonValue.Bool(default),
        "beta" to JsonValue.Bool(beta),
    )

    internal companion object {
        fun fromJson(obj: JsonValue.Obj): Channel = Channel(
            id = obj.stringOrNull("id") ?: "",
            label = obj.stringOrNull("label") ?: "",
            includes = obj.arrayOrNull("includes")?.items?.mapNotNull { (it as? JsonValue.Str)?.value } ?: emptyList(),
            default = obj.boolOrNull("default") ?: false,
            beta = obj.boolOrNull("beta") ?: false,
        )
    }
}

/** A subscribable topic category. */
data class Topic(
    val id: String = "",
    val label: String = "",
    val description: String = "",
    val defaultAudience: String = "",
) {
    internal fun toJson(): JsonValue.Obj = jsonObjectOf(
        "id" to JsonValue.Str(id),
        "label" to JsonValue.Str(label),
        "description" to JsonValue.Str(description),
        "default_audience" to JsonValue.Str(defaultAudience),
    )

    internal companion object {
        fun fromJson(obj: JsonValue.Obj): Topic = Topic(
            id = obj.stringOrNull("id") ?: "",
            label = obj.stringOrNull("label") ?: "",
            description = obj.stringOrNull("description") ?: "",
            defaultAudience = obj.stringOrNull("default_audience") ?: "",
        )
    }
}

/** Effective confirmation setting per public signup source. */
data class ConfirmationConfig(
    val app: Boolean = true,
    val website: Boolean = true,
    val hostedPage: Boolean = true,
) {
    internal fun toJson(): JsonValue.Obj = jsonObjectOf(
        "app" to JsonValue.Bool(app),
        "website" to JsonValue.Bool(website),
        "hosted_page" to JsonValue.Bool(hostedPage),
    )

    internal companion object {
        fun fromJson(obj: JsonValue.Obj?): ConfirmationConfig {
            if (obj == null) return ConfirmationConfig()
            return ConfirmationConfig(
                app = obj.boolOrNull("app") ?: true,
                website = obj.boolOrNull("website") ?: true,
                hostedPage = obj.boolOrNull("hosted_page") ?: true,
            )
        }
    }
}

/** Turnstile bot-check configuration. */
data class TurnstileConfig(
    val mode: String = "off",
    val siteKey: String? = null,
) {
    internal fun toJson(): JsonValue.Obj = jsonObjectOf(
        "mode" to JsonValue.Str(mode),
        "site_key" to jsonStringOrNull(siteKey),
    )

    internal companion object {
        fun fromJson(obj: JsonValue.Obj?): TurnstileConfig {
            if (obj == null) return TurnstileConfig()
            return TurnstileConfig(
                mode = obj.stringOrNull("mode") ?: "off",
                siteKey = obj.stringOrNull("site_key"),
            )
        }
    }
}

/** Public project configuration returned by `GET {project}/v1/config`. */
data class ProjectConfig(
    val apiVersion: Int = 1,
    val project: ProjectInfo = ProjectInfo(),
    val channels: List<Channel> = emptyList(),
    val topics: List<Topic> = emptyList(),
    val platforms: List<String> = emptyList(),
    val promptPolicy: PromptPolicy = PromptPolicy(),
    val confirmation: ConfirmationConfig = ConfirmationConfig(),
    val turnstile: TurnstileConfig = TurnstileConfig(),
    val texts: Map<String, String> = emptyMap(),
    val hostedSubscribeUrl: String = "",
) {
    internal fun toJson(): JsonValue.Obj {
        val textsMap = LinkedHashMap<String, JsonValue>(texts.size)
        for ((k, v) in texts) {
            textsMap[k] = JsonValue.Str(v)
        }
        return jsonObjectOf(
            "api_version" to JsonValue.Num.of(apiVersion),
            "project" to project.toJson(),
            "channels" to JsonValue.Arr(channels.map { it.toJson() }),
            "topics" to JsonValue.Arr(topics.map { it.toJson() }),
            "platforms" to JsonValue.Arr(platforms.map { JsonValue.Str(it) }),
            "prompt_policy" to promptPolicy.toJson(),
            "confirmation" to confirmation.toJson(),
            "turnstile" to turnstile.toJson(),
            "texts" to JsonValue.Obj(textsMap),
            "hosted_subscribe_url" to JsonValue.Str(hostedSubscribeUrl),
        )
    }

    internal companion object {
        fun fromJson(obj: JsonValue.Obj): ProjectConfig {
            val textsObj = obj.objectOrNull("texts")
            val texts = LinkedHashMap<String, String>()
            if (textsObj != null) {
                for ((k, v) in textsObj.fields) {
                    if (v is JsonValue.Str) {
                        texts[k] = v.value
                    }
                }
            }
            return ProjectConfig(
                apiVersion = obj.intOrNull("api_version") ?: 1,
                project = ProjectInfo.fromJson(obj.objectOrNull("project")),
                channels = obj.arrayOrNull("channels")?.items
                    ?.mapNotNull { it as? JsonValue.Obj }
                    ?.map { Channel.fromJson(it) }
                    ?: emptyList(),
                topics = obj.arrayOrNull("topics")?.items
                    ?.mapNotNull { it as? JsonValue.Obj }
                    ?.map { Topic.fromJson(it) }
                    ?: emptyList(),
                platforms = obj.arrayOrNull("platforms")?.items
                    ?.mapNotNull { (it as? JsonValue.Str)?.value }
                    ?: emptyList(),
                promptPolicy = PromptPolicy.fromJson(obj.objectOrNull("prompt_policy")),
                confirmation = ConfirmationConfig.fromJson(obj.objectOrNull("confirmation")),
                turnstile = TurnstileConfig.fromJson(obj.objectOrNull("turnstile")),
                texts = texts,
                hostedSubscribeUrl = obj.stringOrNull("hosted_subscribe_url") ?: "",
            )
        }
    }
}

/** Configuration for constructing a [Bydel] client. */
data class BydelConfig(
    val projectUrl: String,
    val platform: String = "android",
    val version: String? = null,
    val buildChannel: BuildChannel? = null,
    val storage: BydelStorage = MemoryStorage(),
    val events: Boolean = true,
    val openUrl: ((String) -> Unit)? = null,
    val http: BydelHttpClient = HttpUrlConnectionClient(),
    val clock: () -> Long = System::currentTimeMillis,
    val rng: () -> Double = DefaultRandom::nextDouble,
    val uuid: () -> String = DefaultRandom::generateUuidV4,
    val origin: String? = null,
)
