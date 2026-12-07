package io.github.rishibhati.intermux.widget

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.net.Uri
import java.io.File
import java.util.UUID
import org.json.JSONObject

/**
 * The saved copy the widgets render from while InterMux's process is not running, and the app
 * icons they show. Icons are PNG files served by [WidgetIconProvider] under random names, so the
 * launcher loads them itself and no bitmap travels with each widget update.
 */
object WidgetStore {
    private const val STATE = "widget-state.json"
    private const val ICON_PX = 112

    class Saved(val snapshot: JSONObject, val defaultLane: String?)

    fun save(context: Context, snapshot: JSONObject, defaultLane: String?) {
        val doc = JSONObject().put("snapshot", snapshot).put("default", defaultLane ?: JSONObject.NULL)
            .put("saved_at", System.currentTimeMillis())
        val dir = context.filesDir
        val tmp = File(dir, "$STATE.tmp")
        runCatching {
            tmp.writeText(doc.toString())
            if (!tmp.renameTo(File(dir, STATE))) tmp.delete()
        }
    }

    fun load(context: Context): Saved? = runCatching {
        val doc = JSONObject(File(context.filesDir, STATE).readText())
        Saved(doc.getJSONObject("snapshot"), doc.optString("default").takeIf { it.isNotEmpty() && it != "null" })
    }.getOrNull()

    fun iconDir(context: Context): File = File(context.filesDir, "widget-icons")

    /**
     * A content URI for the app's icon, writing the PNG first when it is missing or older than the
     * app. Null when the app is not installed.
     */
    fun iconUri(context: Context, pkg: String): Uri? {
        if (pkg.isEmpty()) return null
        val pm = context.packageManager
        val updated = try {
            pm.getPackageInfo(pkg, 0).lastUpdateTime
        } catch (e: Exception) {
            return null
        }
        val prefs = context.getSharedPreferences("widget-icons", Context.MODE_PRIVATE)
        val token = prefs.getString(pkg, null) ?: UUID.randomUUID().toString().replace("-", "").also {
            prefs.edit().putString(pkg, it).apply()
        }
        val file = File(iconDir(context).apply { mkdirs() }, "$token.png")
        if (!file.isFile || file.lastModified() < updated) {
            val ok = runCatching {
                val drawable = pm.getApplicationIcon(pkg)
                val bitmap = Bitmap.createBitmap(ICON_PX, ICON_PX, Bitmap.Config.ARGB_8888)
                drawable.setBounds(0, 0, ICON_PX, ICON_PX)
                drawable.draw(Canvas(bitmap))
                val tmp = File(file.path + ".tmp")
                tmp.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
                bitmap.recycle()
                tmp.renameTo(file)
            }.getOrDefault(false)
            if (!ok) return null
        }
        return Uri.Builder().scheme("content").authority(WidgetIconProvider.authority(context))
            .appendPath("$token.png").appendQueryParameter("v", file.lastModified().toString()).build()
    }

    /** True when the package is installed (an App switch for a removed app says so). */
    fun installed(context: Context, pkg: String): Boolean = try {
        context.packageManager.getPackageInfo(pkg, 0)
        true
    } catch (e: Exception) {
        false
    }
}
