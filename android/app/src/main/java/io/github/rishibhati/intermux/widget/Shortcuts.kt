package io.github.rishibhati.intermux.widget

import android.content.Context
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.PorterDuffColorFilter
import android.graphics.drawable.Icon
import io.github.rishibhati.intermux.R
import io.github.rishibhati.intermux.VpnState
import io.github.rishibhati.intermux.ui.Glyph
import io.github.rishibhati.intermux.ui.Palette
import io.github.rishibhati.intermux.ui.Tone

/**
 * Open-through shortcuts ("Video · SIM 2" on the home screen: route the app there, then open it)
 * and the dynamic launcher shortcuts (long-press InterMux): Turn on / Turn off and up to two
 * open-through entries for routed apps. Framework ShortcutManager only.
 */
object Shortcuts {
    const val ACTION_OPEN_THROUGH = "io.github.rishibhati.intermux.action.OPEN_THROUGH"
    const val ACTION_TURN_ON = "io.github.rishibhati.intermux.action.TURN_ON_VPN"
    const val ACTION_TURN_OFF = "io.github.rishibhati.intermux.action.TURN_OFF_VPN"

    fun id(pkg: String, identity: String) = "open:$pkg:$identity"

    fun pinSupported(context: Context): Boolean =
        context.getSystemService(ShortcutManager::class.java)?.isRequestPinShortcutSupported == true

    /** "Add to home screen" in an app's Details: an icon that opens the app through this lane. */
    fun pinOpenThrough(
        context: Context, pkg: String, name: String, lane: String, laneTitle: String, identity: String, glyph: Glyph, tone: Tone,
    ): Boolean {
        val sm = context.getSystemService(ShortcutManager::class.java) ?: return false
        if (!sm.isRequestPinShortcutSupported) return false
        return runCatching { sm.requestPinShortcut(openThrough(context, pkg, name, lane, laneTitle, identity, glyph, tone), null) }
            .getOrDefault(false)
    }

    private fun openThrough(
        context: Context, pkg: String, name: String, lane: String, laneTitle: String, identity: String, glyph: Glyph, tone: Tone,
    ): ShortcutInfo {
        val short = laneTitle.substringBefore(" · ")
        val intent = Intent(context, ShortcutActivity::class.java).setAction(ACTION_OPEN_THROUGH)
            .putExtra(Links.EXTRA_APP, pkg).putExtra(Links.EXTRA_NAME, name)
            .putExtra(Links.EXTRA_LANE, lane).putExtra(Links.EXTRA_LANE_ID, identity)
        return ShortcutInfo.Builder(context, id(pkg, identity))
            .setShortLabel("$name · $short")
            .setLongLabel("Open $name through $laneTitle")
            .setIcon(badged(context, pkg, glyph, tone))
            .setIntent(intent)
            .build()
    }

    /** The app's icon with InterMux's small lane badge drawn in. */
    private fun badged(context: Context, pkg: String, glyph: Glyph, tone: Tone): Icon {
        val side = (48 * context.resources.displayMetrics.density).toInt().coerceAtLeast(96)
        val bitmap = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        runCatching { context.packageManager.getApplicationIcon(pkg) }.getOrNull()?.let {
            it.setBounds(0, 0, (side * 0.86f).toInt(), (side * 0.86f).toInt())
            it.draw(canvas)
        }
        val p = Palette.of(context)
        val r = side * 0.2f
        val cx = side - r - 1
        val cy = side - r - 1
        canvas.drawCircle(cx, cy, r, Paint(Paint.ANTI_ALIAS_FLAG).apply { color = p.panel })
        canvas.drawCircle(cx, cy, r, Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = side * 0.025f
            color = p.border
        })
        context.getDrawable(WidgetSkin.glyph(glyph))?.mutate()?.let { g ->
            val inner = (r * 0.62f).toInt()
            g.setBounds((cx - inner).toInt(), (cy - inner).toInt(), (cx + inner).toInt(), (cy + inner).toInt())
            g.colorFilter = PorterDuffColorFilter(p[tone], PorterDuff.Mode.SRC_IN)
            g.draw(canvas)
        }
        return Icon.createWithBitmap(bitmap)
    }

    /** The dynamic launcher shortcuts for this state. Sent only when the set changed. */
    fun refresh(context: Context, m: WidgetModel) {
        val sm = context.getSystemService(ShortcutManager::class.java) ?: return
        val list = ArrayList<ShortcutInfo>()
        if (VpnState.active) {
            list.add(action(context, "turn_off", "Turn off", "Turn off InterMux's VPN", ACTION_TURN_OFF, R.drawable.ic_sc_power))
        } else if (m.head == Head.OFF || m.head == Head.CONSENT) {
            list.add(action(context, "turn_on", "Turn on", "Turn on InterMux's VPN", ACTION_TURN_ON, R.drawable.ic_sc_power))
        }
        // The apps routed from the app most recently, then the others; only through lanes that work now.
        val recent = context.getSharedPreferences("ui", Context.MODE_PRIVATE).getString("recent", "")!!
            .split(',').filter { it.isNotEmpty() }
        val apps = m.lanes.filter { it.problem == null }.flatMap { l -> l.apps.map { it to l } }
            .sortedBy { (a, _) -> recent.indexOf(a.pkg).let { if (it < 0) Int.MAX_VALUE else it } }
            .distinctBy { it.first.pkg }
            .take(2)
        for ((app, lane) in apps) {
            if (!WidgetStore.installed(context, app.pkg)) continue
            list.add(openThrough(context, app.pkg, app.name, lane.name, lane.title, lane.identity, lane.glyph, lane.tone))
        }
        val key = list.joinToString("|") { "${it.id}=${it.shortLabel}" }
        if (key == WidgetPrefs.shortcutKey(context) || sm.isRateLimitingActive) return
        if (runCatching { sm.setDynamicShortcuts(list) }.getOrDefault(false)) WidgetPrefs.setShortcutKey(context, key)
    }

    private fun action(context: Context, id: String, short: String, long: String, action: String, icon: Int): ShortcutInfo =
        ShortcutInfo.Builder(context, id)
            .setShortLabel(short)
            .setLongLabel(long)
            .setIcon(Icon.createWithResource(context, icon))
            .setIntent(Intent(context, ShortcutActivity::class.java).setAction(action))
            .build()
}
