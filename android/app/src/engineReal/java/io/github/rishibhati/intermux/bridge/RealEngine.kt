package io.github.rishibhati.intermux.bridge

/** Compiled when libs/engine.aar is present. */
object RealEngine {
    const val AVAILABLE = true
    fun create(): Engine? = GoEngine()
}
