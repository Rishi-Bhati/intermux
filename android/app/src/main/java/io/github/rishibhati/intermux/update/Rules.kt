package io.github.rishibhati.intermux.update

import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException

/*
 * The rules for update notices: versions, what the update file may say, and which version to offer.
 * No Android classes here. `intermux/updates.py` and the desktop window follow the same rules, and
 * `tests/data/update-vectors.json` holds them for all three.
 */

/** A version in this project's spellings; compares in release order. */
class Version private constructor(private val core: List<Int>, private val stage: Stage, private val numbers: List<Int>) :
    Comparable<Version> {
    private enum class Stage { ALPHA, BETA, RC, RELEASE }

    val beta: Boolean get() = stage != Stage.RELEASE

    override fun compareTo(other: Version): Int =
        compare(core, other.core).takeIf { it != 0 } ?: stage.compareTo(other.stage).takeIf { it != 0 } ?: compare(numbers, other.numbers)

    override fun equals(other: Any?) = other is Version && compareTo(other) == 0
    override fun hashCode() = toString().hashCode()

    override fun toString(): String {
        val text = core.joinToString(".")
        return if (beta) "$text-" + (listOf(stage.name.lowercase()) + numbers).joinToString(".") else text
    }

    companion object {
        private const val N = "[0-9]{1,6}"
        private val PATTERN = Regex(
            "(?:(?:linux|windows|android)-)?v?($N)(?:\\.($N))?(?:\\.($N))?" +
                "(?:[-~]?(alpha|beta|rc)(?:\\.?($N(?:\\.$N)*))?)?(?:\\+a?($N))?",
        )

        /** Reads "3.0.0-beta.2.1", "3.0.0~beta2.1", "linux-v3.0.0-beta.2.1", "3.0.0+a3" and the like, with Android's build number apart. */
        fun parse(text: String): Pair<Version, Int>? {
            if (text.length > 64) return null
            val (major, minor, patch, stage, numbers, build) = PATTERN.matchEntire(text)?.destructured ?: return null
            val version = Version(
                listOf(major, minor, patch).map { it.ifEmpty { "0" }.toInt() },
                if (stage.isEmpty()) Stage.RELEASE else Stage.valueOf(stage.uppercase()),
                if (numbers.isEmpty()) emptyList() else numbers.split('.').map { it.toInt() },
            )
            return version to build.ifEmpty { "0" }.toInt()
        }

        private fun compare(a: List<Int>, b: List<Int>): Int {
            for (i in 0 until minOf(a.size, b.size)) if (a[i] != b[i]) return a[i].compareTo(b[i])
            return a.size.compareTo(b.size)
        }
    }
}

/** A newer version for Android. */
data class Update(val version: Version, val notesUrl: String, val summary: String, val build: Int) {
    /** What "Skip this version" remembers. */
    val key: String get() = if (build == 0) "$version" else "$version+a$build"

    /** The name the app shows: a test build of the same version needs its number. */
    override fun toString() = key
}

object Rules {
    const val MAX_BYTES = 32 * 1024
    private const val MAX_SUMMARY = 200
    private const val DAY = 24 * 60 * 60L
    private val LINK = Regex(
        "https://github\\.com/Rishi-Bhati/intermux/releases(?:/tag/[A-Za-z0-9._+-]+)?" +
            "|https://(?:www\\.)?intermux\\.me(?:/[A-Za-z0-9._+/-]*)?",
    )

    /** True for a release page of this project or a page on intermux.me, and nothing else. */
    fun allowedLink(url: String): Boolean = url.length <= 300 && ".." !in url && LINK.matches(url)

    /** One line of plain text: no control, invisible or direction characters, at most 200 characters. */
    fun plainText(text: String): String {
        val kept = StringBuilder()
        for (c in text.codePoints().toArray()) {
            when (c) {
                in 0x09..0x0d, 0x85, 0x2028, 0x2029 -> kept.append(' ')
                in 0x00..0x1f, in 0x7f..0x9f, 0xad, 0x61c, in 0x200b..0x200f, in 0x202a..0x202e,
                in 0x2060..0x206f, 0xfeff, in 0xfff9..0xfffb, in 0xe0000..0xe007f -> {}
                else -> kept.appendCodePoint(c)
            }
        }
        val line = kept.split(' ').filter { it.isNotEmpty() }.joinToString(" ")
        if (line.codePointCount(0, line.length) <= MAX_SUMMARY) return line
        return line.substring(0, line.offsetByCodePoints(0, MAX_SUMMARY - 1)) + "…"
    }

    class Channel(val version: Version, val notesUrl: String, val summary: String, val platforms: Map<String, Platform>)

    class Platform(val build: Int, val minSdk: Int)

    /** The channels of an update file; null unless every part that is used is valid. */
    fun parse(data: ByteArray): Map<String, Channel>? {
        if (data.size > MAX_BYTES) return null
        return try {
            val doc = obj(StrictJson.parse(data))
            if (doc["schema"] != 1L) return null
            val channels = obj(doc["channels"])
            listOf("stable", "beta").filter { it in channels }.associateWith { channel(obj(channels[it]), stable = it == "stable") }
        } catch (e: BadFile) {
            null
        }
    }

    private fun channel(data: Map<*, *>, stable: Boolean): Channel {
        val version = Version.parse(text(data["version"]))?.first ?: throw BadFile()
        val url = text(data["notes_url"])
        if ((stable && version.beta) || !allowedLink(url)) throw BadFile()
        val summary = if ("summary" in data) text(data["summary"]) else ""
        val listed = obj(data["platforms"])
        val platforms = listOf("linux", "windows", "android").filter { it in listed }.associateWith {
            val entry = obj(listed[it])
            Platform(small(entry, "build"), small(entry, "min_sdk"))
        }
        return Channel(version, url, plainText(summary), platforms)
    }

    private fun obj(value: Any?) = value as? Map<*, *> ?: throw BadFile()
    private fun text(value: Any?) = value as? String ?: throw BadFile()

    private fun small(entry: Map<*, *>, name: String): Int {
        if (name !in entry) return 0
        return (entry[name] as? Long)?.takeIf { it in 0..Int.MAX_VALUE }?.toInt() ?: throw BadFile()
    }

    /** The newest version this copy should hear about. [includeBeta] null follows the running version. */
    fun pick(channels: Map<String, Channel>, platform: String, current: String, includeBeta: Boolean?, sdk: Int): Update? {
        var (version, build) = Version.parse(current) ?: return null
        var found: Update? = null
        for (name in if (includeBeta ?: version.beta) listOf("stable", "beta") else listOf("stable")) {
            val channel = channels[name] ?: continue
            val entry = channel.platforms[platform] ?: continue
            val order = channel.version.compareTo(version).takeIf { it != 0 } ?: entry.build.compareTo(build)
            if (entry.minSdk > sdk || order <= 0) continue
            version = channel.version
            build = entry.build
            found = Update(version, channel.notesUrl, channel.summary, build)
        }
        return found
    }

    /** True when the check on open should run: switched on, and a day since the last try (Unix seconds). */
    fun due(on: Boolean, lastTry: Long, now: Long): Boolean = on && now - lastTry !in 0 until DAY
}

/** The update file breaks a rule, so nothing in it is used. */
private class BadFile : Exception()

/**
 * JSON exactly as the standard has it, with a depth limit. Android's own reader also takes comments,
 * unquoted words and trailing text, and deep nesting can overflow its stack.
 */
internal class StrictJson(private val text: String) {
    private var at = 0

    private fun peek(): Char = if (at < text.length) text[at] else END

    private fun space() {
        while (peek() in " \t\r\n") at++
    }

    private fun take(word: String) {
        if (!text.startsWith(word, at)) throw BadFile()
        at += word.length
    }

    private fun value(depth: Int): Any? {
        if (depth > MAX_DEPTH) throw BadFile()
        space()
        val value: Any? = when (peek()) {
            '{' -> obj(depth)
            '[' -> list(depth)
            '"' -> string()
            't' -> { take("true"); true }
            'f' -> { take("false"); false }
            'n' -> { take("null"); null }
            else -> number()
        }
        space()
        return value
    }

    private fun obj(depth: Int): Map<String, Any?> {
        val out = HashMap<String, Any?>()
        take("{")
        space()
        if (peek() == '}') { at++; return out }
        while (true) {
            space()
            val key = string()
            space()
            take(":")
            out[key] = value(depth + 1)
            if (peek() == '}') { at++; return out }
            take(",")
        }
    }

    private fun list(depth: Int): List<Any?> {
        val out = ArrayList<Any?>()
        take("[")
        space()
        if (peek() == ']') { at++; return out }
        while (true) {
            out.add(value(depth + 1))
            if (peek() == ']') { at++; return out }
            take(",")
        }
    }

    private fun string(): String {
        take("\"")
        val out = StringBuilder()
        while (true) {
            if (at >= text.length) throw BadFile()
            val c = text[at++]
            when {
                c == '"' -> break
                c < ' ' -> throw BadFile()
                c != '\\' -> out.append(c)
                else -> {
                    val escape = if (at < text.length) text[at++] else END
                    val plain = "\"\\/bfnrt".indexOf(escape)
                    if (plain >= 0) out.append("\"\\/\b\u000c\n\r\t"[plain]) else out.append(unicode(escape))
                }
            }
        }
        // Half of a surrogate pair is not text.
        var i = 0
        while (i < out.length) {
            if (out[i].isHighSurrogate() && i + 1 < out.length && out[i + 1].isLowSurrogate()) i++ else if (out[i].isSurrogate()) throw BadFile()
            i++
        }
        return out.toString()
    }

    private fun unicode(escape: Char): Char {
        val hex = text.substring(at, minOf(at + 4, text.length))
        if (escape != 'u' || !HEX.matches(hex)) throw BadFile()
        at += 4
        return hex.toInt(16).toChar()
    }

    private fun number(): Any {
        val match = NUMBER.matchAt(text, at) ?: throw BadFile()
        at = match.range.last + 1
        return match.value.toLongOrNull() ?: match.value.toDouble()
    }

    companion object {
        private const val MAX_DEPTH = 64
        private const val END = '\uffff'
        private val HEX = Regex("[0-9a-fA-F]{4}")
        private val NUMBER = Regex("-?(?:0|[1-9][0-9]*)(?:\\.[0-9]+)?(?:[eE][+-]?[0-9]+)?")

        fun parse(data: ByteArray): Any? {
            // A new decoder reports invalid UTF-8 instead of replacing it.
            val text = try {
                Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(data)).toString()
            } catch (e: CharacterCodingException) {
                throw BadFile()
            }
            val json = StrictJson(text)
            val value = json.value(0)
            if (json.at != text.length) throw BadFile()
            return value
        }
    }
}
