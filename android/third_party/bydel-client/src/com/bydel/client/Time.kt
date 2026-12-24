package com.bydel.client

/**
 * Minimal ISO-8601 UTC timestamp parser and formatter with millisecond precision.
 *
 * Uses Howard Hinnant's civil calendar algorithms so it works identically on all
 * JVM versions and Android API levels without depending on `java.time`.
 */
internal object Time {
    const val MS_PER_DAY: Long = 86_400_000L

    /**
     * Format Unix epoch milliseconds as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
     */
    fun formatIso(epochMs: Long): String {
        val days = floorDiv(epochMs, MS_PER_DAY)
        val remainder = floorMod(epochMs, MS_PER_DAY)
        val (year, month, day) = civilFromDays(days)
        val hour = remainder / 3_600_000L
        val minute = (remainder % 3_600_000L) / 60_000L
        val second = (remainder % 60_000L) / 1_000L
        val millis = remainder % 1_000L

        return buildString(24) {
            appendPad(year, 4)
            append('-')
            appendPad(month, 2)
            append('-')
            appendPad(day, 2)
            append('T')
            appendPad(hour, 2)
            append(':')
            appendPad(minute, 2)
            append(':')
            appendPad(second, 2)
            append('.')
            appendPad(millis, 3)
            append('Z')
        }
    }

    /**
     * Parse an ISO-8601 timestamp into Unix epoch milliseconds, or return `null`
     * if the string is not a valid timestamp.
     */
    fun parseIso(value: String?): Long? {
        if (value == null) return null
        val text = value.trim()
        if (text.length < 19) return null
        if (text[4] != '-' || text[7] != '-' || text[13] != ':' || text[16] != ':') return null
        val sep = text[10]
        if (sep != 'T' && sep != 't' && sep != ' ') return null

        val year = parseDigits(text, 0, 4) ?: return null
        val month = parseDigits(text, 5, 7) ?: return null
        val day = parseDigits(text, 8, 10) ?: return null
        val hour = parseDigits(text, 11, 13) ?: return null
        val minute = parseDigits(text, 14, 16) ?: return null
        val second = parseDigits(text, 17, 19) ?: return null

        if (month !in 1..12 || day < 1 || day > daysInMonth(year, month)) return null
        if (hour !in 0..23 || minute !in 0..59 || second !in 0..60) return null

        var index = 19
        var millis = 0L
        if (index < text.length && text[index] == '.') {
            index += 1
            val start = index
            while (index < text.length && text[index] in '0'..'9') {
                index += 1
            }
            if (index == start) return null
            val fracLen = index - start
            var m = 0L
            for (i in 0 until 3) {
                val digit = if (i < fracLen) (text[start + i] - '0').toLong() else 0L
                m = m * 10L + digit
            }
            millis = m
        }

        val offsetMinutes: Long = when {
            index == text.length -> 0L
            text[index] == 'Z' || text[index] == 'z' -> {
                if (index + 1 != text.length) return null
                0L
            }
            text[index] == '+' || text[index] == '-' -> {
                val sign = if (text[index] == '-') -1L else 1L
                val rest = text.substring(index + 1)
                val (oh, om) = when (rest.length) {
                    2 -> (parseDigits(rest, 0, 2) ?: return null) to 0L
                    4 -> (parseDigits(rest, 0, 2) ?: return null) to (parseDigits(rest, 2, 4) ?: return null)
                    5 -> {
                        if (rest[2] != ':') return null
                        (parseDigits(rest, 0, 2) ?: return null) to (parseDigits(rest, 3, 5) ?: return null)
                    }
                    else -> return null
                }
                if (oh !in 0..23 || om !in 0..59) return null
                sign * (oh * 60L + om)
            }
            else -> return null
        }

        val days = daysFromCivil(year, month, day)
        val seconds = days * 86_400L + hour * 3_600L + minute * 60L + second.coerceAtMost(59L)
        return seconds * 1_000L + millis - offsetMinutes * 60_000L
    }

    private fun parseDigits(text: String, start: Int, end: Int): Long? {
        if (start >= end || end > text.length) return null
        var value = 0L
        for (i in start until end) {
            val ch = text[i]
            if (ch !in '0'..'9') return null
            value = value * 10L + (ch - '0')
        }
        return value
    }

    private fun isLeapYear(year: Long): Boolean {
        return (year % 4L == 0L && year % 100L != 0L) || (year % 400L == 0L)
    }

    private fun daysInMonth(year: Long, month: Long): Long {
        return when (month) {
            1L, 3L, 5L, 7L, 8L, 10L, 12L -> 31L
            4L, 6L, 9L, 11L -> 30L
            2L -> if (isLeapYear(year)) 29L else 28L
            else -> 0L
        }
    }

    private fun daysFromCivil(yearInput: Long, month: Long, day: Long): Long {
        val year = if (month <= 2L) yearInput - 1L else yearInput
        val era = (if (year >= 0L) year else year - 399L) / 400L
        val yearOfEra = year - era * 400L
        val monthPrime = (month + 9L) % 12L
        val dayOfYear = (153L * monthPrime + 2L) / 5L + day - 1L
        val dayOfEra = yearOfEra * 365L + yearOfEra / 4L - yearOfEra / 100L + dayOfYear
        return era * 146_097L + dayOfEra - 719_468L
    }

    private fun civilFromDays(daysInput: Long): Triple<Long, Long, Long> {
        val days = daysInput + 719_468L
        val era = (if (days >= 0L) days else days - 146_096L) / 146_097L
        val dayOfEra = days - era * 146_097L
        val yearOfEra = (dayOfEra - dayOfEra / 1_460L + dayOfEra / 36_524L - dayOfEra / 146_096L) / 365L
        val year = yearOfEra + era * 400L
        val dayOfYear = dayOfEra - (365L * yearOfEra + yearOfEra / 4L - yearOfEra / 100L)
        val monthPrime = (5L * dayOfYear + 2L) / 153L
        val day = dayOfYear - (153L * monthPrime + 2L) / 5L + 1L
        val month = if (monthPrime < 10L) monthPrime + 3L else monthPrime - 9L
        val adjustedYear = if (month <= 2L) year + 1L else year
        return Triple(adjustedYear, month, day)
    }

    private fun floorDiv(a: Long, b: Long): Long {
        var r = a / b
        if ((a xor b) < 0L && r * b != a) {
            r -= 1L
        }
        return r
    }

    private fun floorMod(a: Long, b: Long): Long = a - floorDiv(a, b) * b

    private fun StringBuilder.appendPad(value: Long, width: Int) {
        if (value < 0) {
            append('-')
            val absStr = (-value).toString()
            repeat((width - absStr.length).coerceAtLeast(0)) { append('0') }
            append(absStr)
            return
        }
        val s = value.toString()
        repeat((width - s.length).coerceAtLeast(0)) { append('0') }
        append(s)
    }
}
