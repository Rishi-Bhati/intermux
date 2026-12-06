package io.github.rishibhati.intermux.bridge

import android.content.Context

/** Release builds never ship the fake engine. */
object FakeSupport {
    @Suppress("UNUSED_PARAMETER")
    fun wanted(context: Context, realAvailable: Boolean): Boolean = false

    @Suppress("UNUSED_PARAMETER")
    fun create(context: Context): Engine? = null
}
