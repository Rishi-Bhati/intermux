package io.github.rishibhati.intermux.widget

import android.content.Context
import android.content.pm.ApplicationInfo
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.bridge.Bridge
import io.github.rishibhati.intermux.ui.Snap
import io.github.rishibhati.intermux.vpn.VpnConsent
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.json.JSONObject

/**
 * Pushes widget updates when InterMux's state changes, never on a timer. Woken by VPN state changes,
 * network updates, engine notices and route ops (see Core). A wake-up waits 300 ms to fold bursts
 * together, takes one snapshot, and only when the model changed writes the saved copy and updates the
 * widgets and the dynamic launcher shortcuts.
 */
class WidgetUpdater(private val context: Context, private val bridge: Bridge) {
    private val worker = Executors.newSingleThreadScheduledExecutor { r ->
        Thread(r, "intermux-widgets").apply { isDaemon = true }
    }
    private val pending = AtomicBoolean(false)
    private var lastDefault: String? = null
    private var saved: WidgetModel? = null

    /** The last model built from a live snapshot (null until the first one). */
    @Volatile var model: WidgetModel? = null
        private set

    /** Something changed: refresh soon (bursts fold into one snapshot). */
    fun poke() {
        if (pending.compareAndSet(false, true)) {
            worker.schedule({
                pending.set(false)
                refresh(force = false)
            }, DEBOUNCE_MS, TimeUnit.MILLISECONDS)
        }
    }

    /** A widget setting changed (prompt, live rates): redraw even if the state did not change. */
    fun refreshNow() = worker.execute { refresh(force = true) }

    /** A live-rates tick (screen on, VPN up, board placed). */
    fun ratesTick() = worker.execute { refresh(force = false) }

    private fun refresh(force: Boolean) {
        try {
            if (lastDefault == null) lastDefault = WidgetStore.load(context)?.defaultLane
            val json = snapshot() ?: return
            Snap.parse(json).defaultLane()?.let { lastDefault = it.name }
            val next = WidgetModel.build(
                json,
                consentMissing = VpnConsent.missing(context),
                ratesOn = WidgetPrefs.liveRates(context),
                rememberedDefault = lastDefault,
            )
            val old = model
            model = next
            if (!force && next == old) return
            // The saved copy and the shortcuts only change with the state, not with the rates.
            val bare = next.copy(lanes = next.lanes.map { it.copy(down = null, up = null) }, ratesOn = false)
            if (force || bare != saved) {
                saved = bare
                WidgetStore.save(context, json, lastDefault)
                runCatching { Shortcuts.refresh(context, next) }
                runCatching { DataSimWidget.enableIfDualSim(context, next) }
            }
            Widgets.renderAll(context, next)
        } catch (e: Exception) {
            AppLog.w("widget update failed: ${e.message}")
        }
    }

    private fun snapshot(): JSONObject? {
        fixture()?.let { return it }
        return runCatching {
            JSONObject(bridge.callBlocking("snapshot")).takeIf { it.optBoolean("ok") }?.optJSONObject("result")
        }.getOrNull()
    }

    /**
     * Debug builds only: `files/ui-fixture.json` replaces the engine's snapshot, as in the app, to
     * show networks the emulator cannot have (two SIMs, Ethernet) for screenshots.
     */
    private fun fixture(): JSONObject? {
        if (context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) return null
        val f = File(context.filesDir, "ui-fixture.json")
        return if (f.isFile) runCatching { JSONObject(f.readText()) }.getOrNull() else null
    }

    companion object {
        const val DEBOUNCE_MS = 300L
    }
}
