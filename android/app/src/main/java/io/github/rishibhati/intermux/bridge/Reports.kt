package io.github.rishibhati.intermux.bridge

import android.content.Context
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.BuildInfo
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/** Report zips in `cacheDir/reports`, shared through [ReportProvider]. */
class Reports(private val context: Context) {
    val dir: File = File(context.cacheDir, "reports")

    /** Zip of the app log, engine logs and the snapshot. Returns the file. */
    fun save(snapshotJson: String, networksJson: String, engine: Engine): File {
        dir.mkdirs()
        val name = "intermux-report-" + java.text.SimpleDateFormat("yyyyMMdd-HHmmss", java.util.Locale.US).format(java.util.Date()) + ".zip"
        val file = File(dir, name)
        ZipOutputStream(file.outputStream().buffered()).use { zip ->
            fun add(entry: String, data: ByteArray) {
                zip.putNextEntry(ZipEntry(entry))
                zip.write(data)
                zip.closeEntry()
            }
            add("app.log", AppLog.tail())
            File(context.filesDir, "engine").listFiles { f -> f.isFile && f.name.endsWith(".log") }?.forEach { f ->
                add("engine/" + f.name, tailOf(f, 128 * 1024))
            }
            add("snapshot.json", snapshotJson.toByteArray())
            add("networks.json", networksJson.toByteArray())
            add(
                "system.txt",
                (BuildInfo.describe(context) + "\nengine: ${engine.kind} ${engine.version()}\n").toByteArray(),
            )
        }
        prune(5)
        return file
    }

    private fun tailOf(f: File, max: Int): ByteArray {
        val all = f.readBytes()
        return if (all.size > max) all.copyOfRange(all.size - max, all.size) else all
    }

    private fun prune(keep: Int) {
        val zips = dir.listFiles { f -> f.name.startsWith("intermux-report-") }?.sortedByDescending { it.lastModified() } ?: return
        zips.drop(keep).forEach { it.delete() }
    }

    fun latest(): File? =
        dir.listFiles { f -> f.name.startsWith("intermux-report-") }?.maxByOrNull { it.lastModified() }

    /** A report file by absolute path, only if it lives in the reports folder. */
    fun find(path: String): File? {
        val f = File(path)
        val inside = f.canonicalFile.parentFile == dir.canonicalFile
        return if (inside && f.isFile) f else null
    }

    /** A copy of the app log in the reports folder, so it can be shared. */
    fun logCopy(): File? {
        val bytes = AppLog.tail(512 * 1024)
        if (bytes.isEmpty()) return null
        dir.mkdirs()
        val f = File(dir, "intermux-log.txt")
        f.writeBytes(bytes)
        return f
    }

    companion object {
        /** The web form for bug reports and feature requests (the same page as on Linux, `report.py`). */
        const val PORTAL_URL = "https://reportary.onrender.com/p/nWQbq2dDTlsy89u6XBWG2UV0pz9-vQuR_WnRuU7U7bWUMVi5rqRlwDxhs8j_w6r9/"
    }
}
