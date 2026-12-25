package io.github.rishibhati.intermux.bridge

import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject

/**
 * Takes personal details out of a report: the same rules, in the same order, as
 * `intermux/report_clean.py` and the Windows window's `clean.rs`. `tests/data/report_cleaning.json`
 * holds the cases that all three run, so change a rule in all three.
 *
 * One Cleaner serves one report, so a value has the same placeholder everywhere in it.
 */
class Cleaner(
    home: String? = null,
    users: List<String> = emptyList(),
    hosts: List<String> = emptyList(),
    networks: List<String> = emptyList(),
    carriers: List<String> = emptyList(),
) {
    private val home = homePattern(home)
    private val people = LinkedHashMap<String, String>()
    private val names = LinkedHashMap<String, String>()

    /** Names of networks that adapter names overrule. */
    private val guesses = LinkedHashMap<String, String>()

    /** How many of both come from texts. */
    private var learned = 0
    private val adapters = HashSet<String>()
    private val numbers = HashMap<String, HashMap<String, Int>>()
    private val held = ArrayList<String>()

    init {
        for ((list, word) in listOf(users to "USER", hosts to "HOST")) {
            for (name in list) {
                if (name.length >= 2 && low(name) !in GENERIC_NAMES) people.putIfAbsent(fold(name), word)
            }
        }
        carriers.forEach { addName(it, CARRIER) }
        networks.forEach { addName(it, NETWORK) }
    }

    private fun addName(name: String, kind: String) {
        if (name.isNotBlank() && low(name) !in NO_VALUE) names.putIfAbsent(readable(name), kind)
    }

    /** As [clean] reads it: a name must not match inside a placeholder. */
    private fun readable(name: String) = RESERVED.replace(name, "?")

    private fun guess(name: String, kind: String) {
        val plain = name.replaceFirst(SIM_PREFIX, "").trim()
        if (plain.isNotEmpty() && !ORDINARY_NETWORK.matches(plain)) guesses.putIfAbsent(readable(plain), kind)
    }

    private fun kindOf(name: String): String? = names[name] ?: guesses[name].takeIf { name !in adapters }

    /** Notes the network names a text mentions. Call it for every text before the first [clean]. */
    fun learn(text: String) {
        var at = 0
        while (true) {
            val match = SSID.find(text, at) ?: break
            val from = match.range.last + 1
            val (start, end) = valueAt(text, from, ssidStop(match))
            if (!learnName { if (end - start <= MAX_LEARNED_LENGTH) addName(text.substring(start, end), NETWORK) }) break
            at = maxOf(end, from)
        }
        for (match in LOGGED_NOTICE.findAll(text)) if (!learnName { guess(match.groupValues[1], NETWORK) }) break
    }

    private fun learnName(add: () -> Unit): Boolean {
        if (learned >= MAX_LEARNED) return false
        val known = names.size + guesses.size
        add()
        learned += names.size + guesses.size - known
        return true
    }

    /** Notes the network names of a JSON document, by its keys and in its texts. */
    fun learnJson(value: Any?) {
        when (value) {
            is String -> learn(value)
            is JSONArray -> for (i in 0 until value.length()) learnJson(value.opt(i))
            is JSONObject -> {
                fun text(key: String) = value.opt(key) as? String
                text("ssid")?.let { addName(it, NETWORK) }
                text("carrier")?.let { addName(it, CARRIER) }
                text("network")?.takeIf { !SIM_ID.matches(it) }?.let { guess(it, NETWORK) }
                listOf("iface", "from_iface").forEach { key -> text(key)?.let { adapters.add(it) } }
                (text("kind") ?: text("transport"))?.let { kind ->
                    text("name")?.let { adapters.add(it) }
                    if (kind == "wifi") text("title")?.let { guess(it, NETWORK) }
                    if (kind == "cellular") text("title")?.let { guess(it, CARRIER) }
                }
                (value.opt("notices") as? JSONArray)?.let { notices ->
                    for (i in 0 until notices.length()) {
                        val notice = notices.optJSONObject(i)?.opt("text") as? String ?: continue
                        NOTICE.find(notice)?.let { guess(it.groupValues[1], NETWORK) }
                    }
                }
                for (key in value.keys()) learnJson(value.opt(key))
            }
        }
    }

    /** The document without personal details, keys included. */
    fun cleanJson(value: Any?): Any? = when (value) {
        is String -> clean(value)
        is JSONArray -> JSONArray().also { out -> for (i in 0 until value.length()) out.put(cleanJson(value.opt(i))) }
        is JSONObject -> {
            val out = JSONObject()
            for (key in value.keys().asSequence().toList().sorted()) {
                val item = value.opt(key)
                val cleaned = if (item is String) cleanField(key, item) else cleanJson(item)
                val name = clean(key)
                var unique = name
                var count = 1
                while (out.has(unique)) unique = "$name (${++count})"
                out.put(unique, cleaned)
            }
            out
        }
        else -> value
    }

    private fun cleanField(key: String, text: String): String {
        if (text.isBlank() || low(text) in NO_VALUE) return text
        val name = low(key)
        if (SECRET_KEYS.any { name.endsWith(it) }) return "TOKEN"
        val kind = when {
            name == "ssid" -> NETWORK
            name == "carrier" -> CARRIER
            name == "network" && !SIM_ID.matches(text) -> NETWORK
            else -> return clean(text)
        }
        return numbered(kindOf(text) ?: kind, text)
    }

    /** The text without personal details. */
    fun clean(text: String): String {
        held.clear()
        var t = RESERVED.replace(text, "?")
        t = URL.sub(t) { url(it.groupValues[1]) }
        t = TOKEN.sub(t) { hold("TOKEN") }
        t = webTokens(t)
        t = BEARER.sub(t) { it.groupValues[1] + hold("TOKEN") }
        t = values(t, SECRET, { if (low(it.groupValues[1]) in LINE_SECRETS) "" else null }) { hold("TOKEN") }
        t = EMAIL.sub(t) { number("EMAIL", low(it.value)) }
        t = SID.sub(t) { number("SID", low(it.value)) }
        home?.let { pattern -> t = pattern.sub(t) { hold("~") } }
        t = LINUX_HOME.sub(t) { it.groupValues[1] + hold("USER") }
        t = ENCODED_HOME.sub(t) { it.groupValues[1] + hold("USER") }
        val whole = t
        t = PROFILE.sub(whole) { profile(whole, it) }
        t = RUN_USER.sub(t) { "/run/user/" + hold("UID") }
        // Known names first: one with a space or a quote goes on where the value after `ssid=` ends.
        words((names.keys + guesses.keys).filter { it.length >= 2 && kindOf(it) != null })?.let { pattern ->
            t = pattern.sub(t) { number(kindOf(it.value) ?: NETWORK, it.value) }
        }
        t = values(t, SSID, ::ssidStop) { value ->
            if (HELD.matches(value)) value else putBack(value).let { number(kindOf(it) ?: NETWORK, it) }
        }
        words(people.keys)?.let { pattern ->
            t = pattern.sub(t, fold(t)) { hold(people.getValue(it.value)) }
        }
        t = MAC.sub(t) { number("MAC", low(it.value).filter(Char::isLetterOrDigit)) }
        t = ipv6(t)
        t = IPV4.sub(t) { m ->
            if (m.value.split('.').any { it.toInt() > 255 }) m.value else number("IPv4", m.value)
        }
        return putBack(t)
    }

    /** A file name without personal details that is still a file name. */
    fun fileName(name: String): String = NOT_IN_FILE_NAMES.replace(clean(name), "_")

    /** A finished placeholder is kept as private-use characters until the end, so no later rule changes it. */
    private fun hold(placeholder: String): String {
        held.add(placeholder)
        return "\uE000" + (held.size - 1).toString().map { (DIGIT0 + (it - '0')).toChar() }.joinToString("") + "\uE001"
    }

    private fun putBack(text: String): String = HELD.sub(text) { m ->
        held[m.groupValues[1].fold(0) { n, c -> n * 10 + (c.code - DIGIT0) }]
    }

    /** `IPv4-2`: the number belongs to the value for the whole report. */
    private fun numbered(kind: String, value: String): String {
        val known = numbers.getOrPut(kind) { HashMap() }
        return kind + "-" + known.getOrPut(value) { known.size + 1 }
    }

    private fun number(kind: String, value: String): String = hold(numbered(kind, value))

    /** `eyJ….eyJ….sig`. Every run of letters is read once, however many `eyJ` are in it. */
    private fun webTokens(text: String): String {
        val out = StringBuilder()
        var at = 0
        for (part in WEB_TOKEN_PART.findAll(text)) {
            if (part.range.first < at) continue
            val start = WEB_TOKEN_START.find(part.value) ?: continue
            val rest = WEB_TOKEN_REST.matchAt(text, part.range.last + 1) ?: continue
            out.append(text, at, part.range.first + start.range.first).append(hold("TOKEN"))
            at = rest.range.last + 1
        }
        return out.append(text, at, text.length).toString()
    }

    private fun url(all: String): String {
        val cut = all.indexOfFirst { it == '?' || it == '#' }
        val rest = if (cut < 0) all else all.substring(0, cut)
        val host = rest.substringBefore('/')
        val login = host.lastIndexOf('@')
        return "://" + (if (login < 0) "" else hold("LOGIN@")) + rest.substring(login + 1) + (if (cut < 0) "" else hold("?QUERY"))
    }

    /** `C:\Users\NAME`. A name may have spaces; without a folder after it, it ends at punctuation. */
    private fun profile(text: String, match: MatchResult): String {
        var name = match.groupValues[2]
        var rest = ""
        val next = text.getOrNull(match.range.last + 1)
        if (next != '\\' && next != '/') {
            val cut = name.indexOfAny("',;()[]{}".toCharArray(), 1)
            if (cut > 0) {
                rest = name.substring(cut)
                name = name.substring(0, cut)
            }
        }
        if (low(name.trim()) in KEPT_PROFILES) return match.value
        return match.groupValues[1] + hold("USER") + rest
    }

    /** Replaces the value after every `key=` or `"key": `. */
    private fun values(text: String, key: Regex, stop: (MatchResult) -> String?, make: (String) -> String): String {
        val out = StringBuilder()
        var at = 0
        while (true) {
            val match = key.find(text, at) ?: break
            val from = match.range.last + 1
            val (start, end) = valueAt(text, from, stop(match))
            val value = text.substring(start, end)
            out.append(text, at, start)
            out.append(if (value.isEmpty() || low(value) in NO_VALUE) value else make(value))
            at = maxOf(end, from)
        }
        return out.append(text, at, text.length).toString()
    }

    private fun ipv6(text: String): String {
        val out = StringBuilder()
        var at = 0
        for (match in COLONS.findAll(text)) {
            var start = match.range.first
            var end = match.range.last + 1
            if (start < at || ':' !in match.value) continue
            if (start > 0 && text[start - 1].isLetterOrDigit()) { // "inet6:fe80::1", but not "core::fade"
                start = text.indexOf(':', start)
                if (text.startsWith("::", start)) continue
            }
            if (text.startsWith(":", start) && !text.startsWith("::", start)) start++
            val tail = V4_TAIL.matchAt(text, end)
            var groups = text.substring(minOf(start, end), end)
            if (tail != null && !groups.endsWith(":")) {
                end = tail.range.last + 1
            } else if (groups.endsWith(":") && !groups.endsWith("::")) {
                end--
                groups = groups.dropLast(1)
            }
            if (text.getOrNull(end)?.isLetterOrDigit() == true || !isIpv6(groups)) continue
            out.append(text, at, start).append(number("IPv6", low(text.substring(start, end))))
            at = end
        }
        return out.append(text, at, text.length).toString()
    }

    private fun isIpv6(text: String): Boolean {
        val groups = text.split(':')
        if (":::" in text || text.split("::").size > 2 || groups.any { it.length > 4 }) return false
        val filled = groups.count { it.isNotEmpty() }
        return if ("::" in text) filled in 1..7 else filled >= 4
    }

    private fun ssidStop(match: MatchResult): String? = if (match.groupValues[1] == ":") ",;" else null

    /**
     * Where the value at [at] starts and ends. A quoted one ends at its quote. Any other ends at a
     * character of [stop] or the end of the line, or without [stop] at a space or punctuation.
     */
    private fun valueAt(text: String, at: Int, stop: String?): Pair<Int, Int> {
        var quote = at
        while (text.getOrNull(quote) == '\\') quote++
        val mark = text.getOrNull(quote)
        if (mark == '"' || mark == '\'') {
            val start = quote + 1
            var end = start
            while (end < text.length && text[end] != '\r' && text[end] != '\n' && text[end] != mark) {
                if (text[end] == '\\') {
                    var after = end
                    while (text.getOrNull(after) == '\\') after++
                    if (quote > at && text.getOrNull(after) == mark) break
                    end = after + (after - end) % 2
                } else {
                    end++
                }
            }
            return start to minOf(end, text.length)
        }
        var end = at
        val ends = if (stop != null) "\r\n\"'$stop" else "\"'<>,;&"
        while (end < text.length && text[end] !in ends && (stop != null || !text[end].isWhitespace())) end++
        return at to end
    }

    private companion object {
        const val NETWORK = "NETWORK"
        const val CARRIER = "CARRIER"
        const val DIGIT0 = 0xE010

        /** So many names, and so long ones, are learned from texts. A log could hold any number of them. */
        const val MAX_LEARNED = 200
        const val MAX_LEARNED_LENGTH = 128

        /** Account and device names that say nothing about a person and are ordinary words in a log. */
        val GENERIC_NAMES = setOf(
            "localhost", "localdomain", "ubuntu", "debian", "fedora", "archlinux", "arch", "linux",
            "android", "windows", "root", "user", "intermux", "public", "default",
        )
        val KEPT_PROFILES = setOf("public", "default", "default user", "all users")
        val NO_VALUE = setOf("true", "false", "null", "none", "nil", "<unknown ssid>")
        val LINE_SECRETS = setOf("authorization", "cookie")
        val SECRET_KEYS = listOf(
            "authorization", "cookie", "token", "password", "passwd", "passphrase", "secret",
            "api_key", "api-key", "apikey", "psk", "pwd", "access_key", "access-key", "accesskey",
            "session_id", "session-id", "sessionid",
        )
        val IGNORE = RegexOption.IGNORE_CASE

        val RESERVED = Regex("[\uE000-\uE01F]")
        val HELD = Regex("\uE000([\uE010-\uE019]+)\uE001")
        val URL = Regex("://([^\\s\"'<>]+)")
        val TOKEN = Regex(
            "(?<![A-Za-z0-9])(?:r[sp]k_[0-9A-Fa-f]+|gh[pousr]_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]+)",
        )
        val WEB_TOKEN_PART = Regex("[A-Za-z0-9_-]+")
        val WEB_TOKEN_START = Regex("(?<![A-Za-z0-9])eyJ(?=[A-Za-z0-9_-])")
        val WEB_TOKEN_REST = Regex("\\.[A-Za-z0-9_-]+(?:\\.[A-Za-z0-9_-]+)?")

        /** A login after "Basic" is base64, which has capitals or digits inside: "basic functions" is no login. */
        val BEARER = Regex(
            "(?<![A-Za-z0-9])((?i:bearer)[ \\t]+(?=[^\\s\"'<>,;]{8})|(?i:authorization[ \\t]+basic)[ \\t]+" +
                "|(?i:basic)[ \\t]+(?=[A-Za-z0-9+/]{8})(?=.[a-z+/]*[A-Z0-9]))[^\\s\"'<>,;]+",
        )
        val SECRET = Regex(
            "(authorization|cookie|token|password|passwd|passphrase|secret|api[_-]?key|psk|pwd" +
                "|access[_-]?key|session[_-]?id)" +
                "(?:\\\\*[\"'])?[ \\t]*[:=]=?[ \\t]*",
            IGNORE,
        )

        /** Only the word itself ignores capitals: Android would also take İ, ı and ſ for a letter of [A-Za-z]. */
        val SSID = Regex("(?<![A-Za-z0-9])(?i:ssid)(?: [0-9]+)?(?:\\\\*[\"'])?[ \\t]*([:=])=?[ \\t]*")
        const val LOCAL = "[^\\s@<>\"'(),;:\\\\/\\[\\]=]"
        val EMAIL = Regex("(?<!$LOCAL)$LOCAL+@(?:[\\p{L}\\p{N}-]+\\.){1,20}\\p{L}{2,}")
        val SID = Regex("(?<![A-Za-z0-9-])[Ss]-1-(?:5-21|12-1)(?:-[0-9]+){1,20}")
        val LINUX_HOME = Regex("((?:/home|/run/media|(?<![\\p{L}\\p{N}_.~\uE001-])/media)/)[^/\\s\"'<>:,;)]+")

        /** The same folders in a part of a URL: `%2Fhome%2Fmira`. */
        val ENCODED_HOME = Regex(
            "((?:%2F|%5C)(?:home|run%2Fmedia|Users|Documents%20and%20Settings)(?:%2F|%5C))" +
                "[^\\s\"'<>:,;)&/\\\\]+?(?=%2F|%5C|[\\s\"'<>:,;)&/\\\\]|\\z)",
            IGNORE,
        )
        val PROFILE = Regex(
            "((?:\\\\{1,4}|/)(?:Users|Documents and Settings)(?:\\\\{1,4}|/))([^\\\\/:*?\"<>|\\r\\n\\t]+)",
            IGNORE,
        )
        val RUN_USER = Regex("/run/user/[0-9]+")
        val MAC = Regex(
            "(?<![0-9A-Za-z])[0-9A-Fa-f]{2}([:-])[0-9A-Fa-f]{2}(?:\\1[0-9A-Fa-f]{2}){4,40}(?![0-9A-Za-z])" +
                "|(?<![0-9A-Za-z.])[0-9A-Fa-f]{4}\\.[0-9A-Fa-f]{4}\\.[0-9A-Fa-f]{4}(?!\\.?[0-9A-Za-z])",
        )
        val COLONS = Regex("[0-9A-Fa-f:]+")
        val V4_TAIL = Regex("(?:\\.[0-9]{1,3}){3}(?![0-9])")
        val IPV4 = Regex("(?<![0-9])(?<![0-9]\\.)[0-9]{1,3}(?:\\.[0-9]{1,3}){3}(?![0-9])")
        val NOT_IN_FILE_NAMES = Regex("[\\\\/:*?\"<>|]")

        val SIM_ID = Regex("sim:[0-9]+")
        val SIM_PREFIX = Regex("^SIM [^·]*· ")

        /** Words that stand for a kind of network or an adapter, not for one person's network. */
        val ORDINARY_NETWORK = Regex(
            "(?:wi-?fi|mobile data|ethernet|usb|local area connection|sim|vpn) ?[0-9]*" +
                "|(?:s?wlan|eth|rmnet|rmnet_data|ccmni|tun|wg)[0-9]+",
            IGNORE,
        )

        /** `NAME is gone. Chat paused until it returns.` */
        const val NOTICE_TEXT = "([^\\r\\n]{1,128}?) is (?:gone|back|no longer the default data SIM|the default data SIM)"
        val NOTICE = Regex("^$NOTICE_TEXT")
        val LOGGED_NOTICE = Regex("notice: $NOTICE_TEXT")

        fun low(text: String): String = text.lowercase(Locale.ROOT)

        /** The same for a capital and all its small letters, such as ı and i or ς and σ. As long as [text]. */
        fun fold(text: String): String = String(CharArray(text.length) { text[it].uppercaseChar().lowercaseChar() })

        /** Like `replace`, but what [make] gives is put in as it is. The matches come from [seen], which is as long. */
        fun Regex.sub(text: String, seen: String = text, make: (MatchResult) -> String): String {
            val out = StringBuilder()
            var at = 0
            for (match in findAll(seen)) {
                out.append(text, at, match.range.first).append(make(match))
                at = match.range.last + 1
            }
            return if (at == 0) text else out.append(text, at, text.length).toString()
        }

        fun homePattern(home: String?): Regex? {
            val folder = home.orEmpty().trimEnd('\\', '/')
            if (folder.isEmpty()) return null
            val end = "(?![\\p{L}\\p{N}_.-])"
            if ('\\' !in folder) return Regex(Regex.escape(folder) + end)
            return Regex(folder.split(Regex("[\\\\/]+")).joinToString("(?:\\\\{1,4}|/)") { Regex.escape(it) } + end, IGNORE)
        }

        /** Matches any of the names as a word of its own, the longest first. */
        fun words(names: Collection<String>): Regex? {
            if (names.isEmpty()) return null
            val parts = names.sortedWith(compareBy({ -it.length }, { it })).map { name ->
                val before = if (name.first().isLetterOrDigit()) "(?<![\\p{L}\\p{N}])" else ""
                val after = if (name.last().isLetterOrDigit()) "(?![\\p{L}\\p{N}])" else ""
                before + Regex.escape(name) + after
            }
            return Regex(parts.joinToString("|"))
        }
    }
}
