package io.github.rishibhati.intermux.bridge

import android.content.Context

/**
 * Picks the engine at start-up. [RealEngine] exists in two flavours (`src/engineReal`, with
 * libs/engine.aar, and `src/engineNone`, without it); [FakeSupport] exists in the debug build only.
 */
object EngineFactory {
    fun create(context: Context): Engine {
        if (FakeSupport.wanted(context, RealEngine.AVAILABLE)) {
            FakeSupport.create(context)?.let { return it }
        }
        return RealEngine.create() ?: UnavailableEngine()
    }
}
