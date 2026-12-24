package com.bydel.client

/**
 * Self-contained RFC 8259 JSON parser and serializer so the core library has
 * zero dependencies outside the Kotlin standard library.
 */
internal sealed interface JsonValue {
    fun toJsonString(): String

    data object Null : JsonValue {
        override fun toJsonString(): String = "null"
    }

    data class Bool(val value: Boolean) : JsonValue {
        override fun toJsonString(): String = if (value) "true" else "false"
    }

    data class Num(val raw: String) : JsonValue {
        fun asLong(): Long? = raw.toLongOrNull() ?: asDouble()?.let { d ->
            if (d.isFinite() && d >= Long.MIN_VALUE.toDouble() && d <= Long.MAX_VALUE.toDouble() && d == d.toLong().toDouble()) {
                d.toLong()
            } else {
                null
            }
        }

        fun asInt(): Int? = asLong()?.let { if (it in Int.MIN_VALUE..Int.MAX_VALUE) it.toInt() else null }

        fun asDouble(): Double? = raw.toDoubleOrNull()

        override fun toJsonString(): String = raw

        companion object {
            fun of(value: Long): Num = Num(value.toString())
            fun of(value: Int): Num = Num(value.toString())
            fun of(value: Double): Num {
                require(value.isFinite()) { "JSON numbers must be finite" }
                return Num(value.toString())
            }
        }
    }

    data class Str(val value: String) : JsonValue {
        override fun toJsonString(): String = encodeJsonString(value)
    }

    data class Arr(val items: List<JsonValue>) : JsonValue {
        override fun toJsonString(): String = buildString {
            append('[')
            items.forEachIndexed { index, item ->
                if (index > 0) append(',')
                append(item.toJsonString())
            }
            append(']')
        }
    }

    data class Obj(val fields: Map<String, JsonValue>) : JsonValue {
        operator fun get(key: String): JsonValue? = fields[key]

        fun stringOrNull(key: String): String? = (fields[key] as? Str)?.value
        fun boolOrNull(key: String): Boolean? = (fields[key] as? Bool)?.value
        fun longOrNull(key: String): Long? = (fields[key] as? Num)?.asLong()
        fun intOrNull(key: String): Int? = (fields[key] as? Num)?.asInt()
        fun doubleOrNull(key: String): Double? = (fields[key] as? Num)?.asDouble()
        fun objectOrNull(key: String): Obj? = fields[key] as? Obj
        fun arrayOrNull(key: String): Arr? = fields[key] as? Arr

        override fun toJsonString(): String = buildString {
            append('{')
            var first = true
            for ((k, v) in fields) {
                if (!first) append(',')
                first = false
                append(encodeJsonString(k))
                append(':')
                append(v.toJsonString())
            }
            append('}')
        }
    }
}

internal fun jsonObjectOf(vararg pairs: Pair<String, JsonValue>): JsonValue.Obj {
    val map = LinkedHashMap<String, JsonValue>(pairs.size)
    for ((k, v) in pairs) {
        map[k] = v
    }
    return JsonValue.Obj(map)
}

internal fun jsonStringOrNull(value: String?): JsonValue =
    if (value == null) JsonValue.Null else JsonValue.Str(value)

internal object JsonParser {
    fun parseOrNull(input: String?): JsonValue? {
        if (input.isNullOrBlank()) return null
        return try {
            parse(input)
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    fun parseObjectOrNull(input: String?): JsonValue.Obj? = parseOrNull(input) as? JsonValue.Obj

    fun parse(input: String): JsonValue {
        val reader = Reader(input)
        reader.skipWhitespace()
        val value = reader.readValue()
        reader.skipWhitespace()
        if (!reader.isAtEnd()) {
            throw IllegalArgumentException("Unexpected trailing character at position ${reader.pos}")
        }
        return value
    }

    private class Reader(private val input: String) {
        var pos: Int = 0
            private set

        fun isAtEnd(): Boolean = pos >= input.length

        fun skipWhitespace() {
            while (pos < input.length) {
                when (input[pos]) {
                    ' ', '\t', '\r', '\n' -> pos++
                    else -> return
                }
            }
        }

        fun readValue(): JsonValue {
            if (isAtEnd()) throw IllegalArgumentException("Unexpected end of JSON input")
            return when (val ch = input[pos]) {
                '{' -> readObject()
                '[' -> readArray()
                '"' -> JsonValue.Str(readString())
                't' -> readLiteral("true", JsonValue.Bool(true))
                'f' -> readLiteral("false", JsonValue.Bool(false))
                'n' -> readLiteral("null", JsonValue.Null)
                '-', in '0'..'9' -> readNumber()
                else -> throw IllegalArgumentException("Unexpected character '$ch' at position $pos")
            }
        }

        private fun readLiteral(expected: String, result: JsonValue): JsonValue {
            if (!input.regionMatches(pos, expected, 0, expected.length)) {
                throw IllegalArgumentException("Expected '$expected' at position $pos")
            }
            pos += expected.length
            return result
        }

        private fun readObject(): JsonValue.Obj {
            pos++ // '{'
            skipWhitespace()
            val map = LinkedHashMap<String, JsonValue>()
            if (!isAtEnd() && input[pos] == '}') {
                pos++
                return JsonValue.Obj(map)
            }
            while (true) {
                skipWhitespace()
                if (isAtEnd() || input[pos] != '"') {
                    throw IllegalArgumentException("Expected string key at position $pos")
                }
                val key = readString()
                skipWhitespace()
                if (isAtEnd() || input[pos] != ':') {
                    throw IllegalArgumentException("Expected ':' at position $pos")
                }
                pos++
                skipWhitespace()
                val value = readValue()
                map[key] = value
                skipWhitespace()
                if (isAtEnd()) throw IllegalArgumentException("Unterminated JSON object")
                when (input[pos]) {
                    ',' -> pos++
                    '}' -> {
                        pos++
                        return JsonValue.Obj(map)
                    }
                    else -> throw IllegalArgumentException("Expected ',' or '}' at position $pos")
                }
            }
        }

        private fun readArray(): JsonValue.Arr {
            pos++ // '['
            skipWhitespace()
            val list = ArrayList<JsonValue>()
            if (!isAtEnd() && input[pos] == ']') {
                pos++
                return JsonValue.Arr(list)
            }
            while (true) {
                skipWhitespace()
                list.add(readValue())
                skipWhitespace()
                if (isAtEnd()) throw IllegalArgumentException("Unterminated JSON array")
                when (input[pos]) {
                    ',' -> pos++
                    ']' -> {
                        pos++
                        return JsonValue.Arr(list)
                    }
                    else -> throw IllegalArgumentException("Expected ',' or ']' at position $pos")
                }
            }
        }

        private fun readString(): String {
            pos++ // '"'
            val sb = StringBuilder()
            while (pos < input.length) {
                val ch = input[pos++]
                when {
                    ch == '"' -> return sb.toString()
                    ch == '\\' -> {
                        if (pos >= input.length) throw IllegalArgumentException("Unterminated escape sequence")
                        when (val esc = input[pos++]) {
                            '"' -> sb.append('"')
                            '\\' -> sb.append('\\')
                            '/' -> sb.append('/')
                            'b' -> sb.append('\b')
                            'f' -> sb.append('\u000C')
                            'n' -> sb.append('\n')
                            'r' -> sb.append('\r')
                            't' -> sb.append('\t')
                            'u' -> sb.append(readHexEscape())
                            else -> throw IllegalArgumentException("Invalid escape '\\$esc' at position ${pos - 1}")
                        }
                    }
                    ch.code < 0x20 -> throw IllegalArgumentException("Unescaped control character in JSON string")
                    else -> sb.append(ch)
                }
            }
            throw IllegalArgumentException("Unterminated JSON string")
        }

        private fun readHexEscape(): Char {
            if (pos + 4 > input.length) {
                throw IllegalArgumentException("Incomplete unicode escape at position $pos")
            }
            var code = 0
            for (i in 0 until 4) {
                val c = input[pos++]
                val digit = when (c) {
                    in '0'..'9' -> c - '0'
                    in 'a'..'f' -> c - 'a' + 10
                    in 'A'..'F' -> c - 'A' + 10
                    else -> throw IllegalArgumentException("Invalid hex digit '$c' in unicode escape")
                }
                code = (code shl 4) or digit
            }
            return code.toChar()
        }

        private fun readNumber(): JsonValue.Num {
            val start = pos
            if (input[pos] == '-') pos++
            if (isAtEnd()) throw IllegalArgumentException("Invalid JSON number at position $start")
            if (input[pos] == '0') {
                pos++
                if (!isAtEnd() && input[pos] in '0'..'9') {
                    throw IllegalArgumentException("Leading zero in JSON number at position $start")
                }
            } else if (input[pos] in '1'..'9') {
                while (!isAtEnd() && input[pos] in '0'..'9') pos++
            } else {
                throw IllegalArgumentException("Invalid JSON number at position $start")
            }

            if (!isAtEnd() && input[pos] == '.') {
                pos++
                if (isAtEnd() || input[pos] !in '0'..'9') {
                    throw IllegalArgumentException("Expected fractional digit at position $pos")
                }
                while (!isAtEnd() && input[pos] in '0'..'9') pos++
            }

            if (!isAtEnd() && (input[pos] == 'e' || input[pos] == 'E')) {
                pos++
                if (!isAtEnd() && (input[pos] == '+' || input[pos] == '-')) pos++
                if (isAtEnd() || input[pos] !in '0'..'9') {
                    throw IllegalArgumentException("Expected exponent digit at position $pos")
                }
                while (!isAtEnd() && input[pos] in '0'..'9') pos++
            }

            return JsonValue.Num(input.substring(start, pos))
        }
    }
}

private fun encodeJsonString(value: String): String {
    val sb = StringBuilder(value.length + 2)
    sb.append('"')
    for (ch in value) {
        when (ch) {
            '"' -> sb.append("\\\"")
            '\\' -> sb.append("\\\\")
            '\b' -> sb.append("\\b")
            '\u000C' -> sb.append("\\f")
            '\n' -> sb.append("\\n")
            '\r' -> sb.append("\\r")
            '\t' -> sb.append("\\t")
            else -> {
                if (ch.code < 0x20) {
                    sb.append("\\u")
                    val hex = ch.code.toString(16).padStart(4, '0')
                    sb.append(hex)
                } else {
                    sb.append(ch)
                }
            }
        }
    }
    sb.append('"')
    return sb.toString()
}
