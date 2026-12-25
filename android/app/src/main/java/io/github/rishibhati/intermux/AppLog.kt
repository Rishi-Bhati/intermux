package io.github.rishibhati.intermux

import android.util.Log
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** A small rolling log file (`files/logs/intermux.log`, one `.1` backup) that reports include. */
object AppLog {
    private const val TAG = "InterMux"
    private const val MAX_BYTES = 256 * 1024L
    private var file: File? = null
    private val stamp = SimpleDateFormat("MM-dd HH:mm:ss.SSS", Locale.US)

    fun init(dir: File) {
        synchronized(this) {
            dir.mkdirs()
            file = File(dir, "intermux.log")
        }
    }

    fun file(): File? = file

    fun i(msg: String) = write(Log.INFO, msg)
    fun w(msg: String) = write(Log.WARN, msg)
    fun e(msg: String) = write(Log.ERROR, msg)
    fun d(msg: String) = write(Log.DEBUG, msg)

    /** Level numbers follow android.util.Log (2 verbose .. 7 assert); the engine uses the same. */
    fun write(level: Int, msg: String) {
        Log.println(level, TAG, msg)
        val f = file ?: return
        synchronized(this) {
            try {
                if (f.length() > MAX_BYTES) {
                    val old = File(f.path + ".1")
                    old.delete()
                    f.renameTo(old)
                }
                val tag = when (level) {
                    Log.ERROR -> "E"
                    Log.WARN -> "W"
                    Log.DEBUG -> "D"
                    Log.VERBOSE -> "V"
                    else -> "I"
                }
                f.appendText("${stamp.format(Date())} $tag $msg\n")
            } catch (_: Exception) {
            }
        }
    }

    /** The tail of the log (this file and its backup), for reports. */
    fun tail(maxBytes: Int = 128 * 1024): ByteArray {
        val f = file ?: return ByteArray(0)
        synchronized(this) {
            val parts = listOf(File(f.path + ".1"), f).filter { it.isFile }.map { it.readBytes() }
            return lastLines(parts.fold(ByteArray(0)) { a, b -> a + b }, maxBytes)
        }
    }

    /** The whole lines in the last [maxBytes]: half an address at the cut would not be recognised as one. */
    fun lastLines(all: ByteArray, maxBytes: Int): ByteArray {
        if (all.size <= maxBytes) return all
        val from = all.size - maxBytes
        val line = (from until all.size).firstOrNull { all[it] == '\n'.code.toByte() } ?: (from - 1)
        return all.copyOfRange(line + 1, all.size)
    }
}
