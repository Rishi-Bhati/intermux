package com.bydel.client

import java.security.SecureRandom

internal object DefaultRandom {
    private val secureRandom = SecureRandom()

    /** Returns a uniform random number in `[0.0, 1.0)`. */
    fun nextDouble(): Double = secureRandom.nextDouble()

    /** Generates a cryptographically random UUID v4 string. */
    fun generateUuidV4(): String {
        val bytes = ByteArray(16)
        secureRandom.nextBytes(bytes)
        bytes[6] = ((bytes[6].toInt() and 0x0f) or 0x40).toByte()
        bytes[8] = ((bytes[8].toInt() and 0x3f) or 0x80).toByte()

        return buildString(36) {
            for (i in bytes.indices) {
                if (i == 4 || i == 6 || i == 8 || i == 10) append('-')
                val b = bytes[i].toInt() and 0xff
                append(HEX_CHARS[b ushr 4])
                append(HEX_CHARS[b and 0x0f])
            }
        }
    }

    private val HEX_CHARS = "0123456789abcdef".toCharArray()
}
