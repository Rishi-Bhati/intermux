package io.github.rishibhati.intermux.apps

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.drawable.Drawable
import android.util.LruCache

/** One launcher app. */
data class AppEntry(val label: String, val packageName: String, val uid: Int)

/** Launcher apps (label, package, uid), lazy small icons, launching. Needs only the `<queries>` entry. */
class AppCatalog(private val context: Context) {
    private val pm: PackageManager = context.packageManager
    private val icons = object : LruCache<String, Bitmap>(96) {}

    @Volatile
    private var cache: List<AppEntry>? = null

    /** All apps with a launcher entry, sorted by label. Cached until [refresh]. */
    fun list(): List<AppEntry> = cache ?: load().also { cache = it }

    fun refresh() {
        cache = null
    }

    private fun load(): List<AppEntry> {
        val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val seen = HashSet<String>()
        val out = ArrayList<AppEntry>()
        for (info in pm.queryIntentActivities(intent, 0)) {
            val ai = info.activityInfo?.applicationInfo ?: continue
            if (ai.packageName == context.packageName || !seen.add(ai.packageName)) continue
            out.add(AppEntry(info.loadLabel(pm).toString(), ai.packageName, ai.uid))
        }
        out.sortBy { it.label.lowercase() }
        return out
    }

    /** The app for a package name, whether or not it has a launcher entry, or null when not installed. */
    fun resolve(packageName: String): AppEntry? {
        if (packageName.isBlank()) return null
        list().firstOrNull { it.packageName == packageName }?.let { return it }
        return try {
            val ai = pm.getApplicationInfo(packageName, 0)
            if (pm.getLaunchIntentForPackage(packageName) == null) null
            else AppEntry(ai.loadLabel(pm).toString(), packageName, ai.uid)
        } catch (e: PackageManager.NameNotFoundException) {
            null
        }
    }

    fun uid(packageName: String): Int = resolve(packageName)?.uid ?: -1

    /** Starts the app's launcher activity. False when it has none. */
    fun launch(packageName: String): Boolean {
        val intent = pm.getLaunchIntentForPackage(packageName) ?: return false
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        return try {
            context.startActivity(intent)
            true
        } catch (e: RuntimeException) {
            false
        }
    }

    /** A small bitmap of the app's icon (cached). `sizePx` is the edge length. */
    fun icon(packageName: String, sizePx: Int): Bitmap? {
        val key = "$packageName@$sizePx"
        icons.get(key)?.let { return it }
        val drawable: Drawable = try {
            pm.getApplicationIcon(packageName)
        } catch (e: PackageManager.NameNotFoundException) {
            return null
        }
        val bitmap = Bitmap.createBitmap(sizePx, sizePx, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        drawable.setBounds(0, 0, sizePx, sizePx)
        drawable.draw(canvas)
        icons.put(key, bitmap)
        return bitmap
    }
}
