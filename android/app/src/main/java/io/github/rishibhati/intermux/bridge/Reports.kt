package io.github.rishibhati.intermux.bridge

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.BuildInfo
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener

/** One file for a report: its text, or why it is [missing]. */
class ReportPart(val name: String, val text: String = "", val json: Boolean = false, val missing: String? = null)

/** Report zips in `cacheDir/reports`, shared through [ReportProvider]. */
class Reports(private val context: Context) {
    val dir: File = File(context.cacheDir, "reports")

    init {
        dropOldFiles()
    }

    /** Zip of the app log, engine logs and the snapshot, without personal details. Returns the file. */
    fun save(snapshotJson: String, networksJson: String, engine: Engine): File {
        dir.mkdirs()
        val name = "intermux-report-" + java.text.SimpleDateFormat("yyyyMMdd-HHmmss", java.util.Locale.US).format(java.util.Date()) + ".zip"
        val parts = ArrayList<ReportPart>()
        val log = AppLog.tail()
        parts += if (log.isEmpty()) ReportPart("app.log", missing = "nothing has been written yet") else ReportPart("app.log", String(log))
        File(context.filesDir, "engine").listFiles { f -> f.isFile && f.name.endsWith(".log") }?.sorted()?.forEach { f ->
            parts += try {
                ReportPart("engine/" + f.name, String(AppLog.lastLines(f.readBytes(), 128 * 1024)))
            } catch (e: java.io.IOException) {
                ReportPart("engine/" + f.name, missing = "could not read it: ${e.message}")
            }
        }
        parts += ReportPart("snapshot.json", snapshotJson, json = true)
        parts += ReportPart("networks.json", networksJson, json = true)
        parts += ReportPart("system.txt", BuildInfo.describe(context) + "\nengine: ${engine.kind} ${engine.version()}\n")
        val file = File(dir, name)
        ZipOutputStream(file.outputStream().buffered()).use { zip ->
            for ((entry, text) in cleaned(cleaner(), parts)) {
                zip.putNextEntry(ZipEntry(entry))
                zip.write(text.toByteArray())
                zip.closeEntry()
            }
        }
        prune(5)
        return file
    }

    /** Knows the phone's own name, unless it is just the model, which a report may say. */
    private fun cleaner(): Cleaner {
        val phone = Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
        return Cleaner(hosts = listOfNotNull(phone).filter { !it.equals(Build.MODEL, ignoreCase = true) })
    }

    /** Deletes the files from before the last update, so every file for sharing is from this version. */
    private fun dropOldFiles() {
        val updated = try {
            context.packageManager.getPackageInfo(context.packageName, 0).lastUpdateTime
        } catch (e: PackageManager.NameNotFoundException) {
            return
        }
        dir.listFiles { f -> f.isFile && f.lastModified() < updated }?.forEach { it.delete() }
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

    /**
     * A copy of the app log in the reports folder without personal details, so it can be shared.
     * [snapshotJson] and [networksJson] tell the names of the networks.
     */
    fun logCopy(snapshotJson: String, networksJson: String): File? {
        val bytes = AppLog.tail(512 * 1024)
        if (bytes.isEmpty()) return null
        dir.mkdirs()
        val f = File(dir, "intermux-log.txt")
        val known = listOf(ReportPart("", snapshotJson, json = true), ReportPart("", networksJson, json = true))
        f.writeText(cleaned(cleaner(), known + ReportPart(f.name, String(bytes))).last().second)
        return f
    }

    companion object {
        /** The files of a report, cleaned with one [cleaner]. What is missing is listed in `left-out.txt`. */
        fun cleaned(cleaner: Cleaner, parts: List<ReportPart>): List<Pair<String, String>> {
            val documents = parts.map { if (it.json) parse(it.text) else null }
            parts.forEachIndexed { i, part -> documents[i]?.let(cleaner::learnJson) ?: cleaner.learn(part.missing ?: part.text) }
            val out = ArrayList<Pair<String, String>>()
            val leftOut = StringBuilder()
            parts.forEachIndexed { i, part ->
                val name = part.name.split('/').joinToString("/") { cleaner.fileName(it) }
                when {
                    part.missing != null -> leftOut.append(name).append(": ").append(cleaner.clean(part.missing)).append('\n')
                    else -> out += name to (documents[i]?.let { cleaner.cleanJson(it).toString() } ?: cleaner.clean(part.text))
                }
            }
            if (leftOut.isNotEmpty()) out += "left-out.txt" to "These files are not in the report:\n\n$leftOut"
            return out
        }

        private fun parse(json: String): Any? = try {
            JSONTokener(json).nextValue().takeIf { it is JSONObject || it is JSONArray }
        } catch (e: JSONException) {
            null
        }

        /** The web form for bug reports and feature requests (the same page as on Linux, `report.py`). */
        const val PORTAL_URL = "https://reportary.onrender.com/p/nWQbq2dDTlsy89u6XBWG2UV0pz9-vQuR_WnRuU7U7bWUMVi5rqRlwDxhs8j_w6r9/"
    }
}
