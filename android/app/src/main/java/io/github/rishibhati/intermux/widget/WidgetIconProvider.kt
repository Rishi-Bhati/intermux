package io.github.rishibhati.intermux.widget

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException

/**
 * Serves the widgets' app icons to the launcher, read-only. Exported because the launcher reads the
 * URIs itself; file names are random tokens, so other apps cannot probe which apps are routed, and
 * nothing can be listed or written.
 */
class WidgetIconProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("read-only")
        val name = uri.lastPathSegment ?: throw FileNotFoundException()
        if (!NAME.matches(name) || uri.pathSegments.size != 1) throw FileNotFoundException()
        val file = File(WidgetStore.iconDir(context!!), name)
        if (!file.isFile) throw FileNotFoundException()
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun getType(uri: Uri): String = "image/png"

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, selectionArgs: Array<out String>?, sortOrder: String?): Cursor? = null

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0

    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?): Int = 0

    companion object {
        private val NAME = Regex("[0-9a-f]{32}\\.png")

        fun authority(context: Context): String = "${context.packageName}.widgeticons"
    }
}
