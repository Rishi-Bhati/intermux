package com.bydel.client

import java.io.File

/**
 * Persistence adapter for Bydel's single JSON state blob.
 *
 * Implementations should return `null` when nothing has been stored yet, and
 * persist the exact string passed to [set].
 */
interface BydelStorage {
    fun get(): String?
    fun set(value: String)
}

/** Thread-safe in-memory storage adapter, useful for tests and ephemeral sessions. */
class MemoryStorage(initial: String? = null) : BydelStorage {
    @Volatile
    private var value: String? = initial

    override fun get(): String? = value

    override fun set(value: String) {
        this.value = value
    }

    /** Returns the currently persisted JSON blob, if any. */
    fun snapshot(): String? = value
}

/**
 * File-backed storage adapter that writes atomically via a temporary file in
 * the same directory and an atomic rename.
 *
 * Uses only `java.io.File` APIs so it remains compatible with Android API 21+
 * as well as standard JVM runtimes.
 */
class FileStorage(private val file: File) : BydelStorage {
    private val ioLock = Any()

    override fun get(): String? = synchronized(ioLock) {
        if (!file.exists()) return null
        return runCatching { file.readText(Charsets.UTF_8) }.getOrNull()
    }

    override fun set(value: String) {
        synchronized(ioLock) {
            val parent = file.absoluteFile.parentFile
            if (parent != null && !parent.exists()) {
                parent.mkdirs()
            }
            val tmp = File(parent, ".${file.name}.${System.nanoTime()}.tmp")
            try {
                tmp.writeText(value, Charsets.UTF_8)
                if (!tmp.renameTo(file)) {
                    if (file.exists()) {
                        file.delete()
                    }
                    if (!tmp.renameTo(file)) {
                        file.writeText(value, Charsets.UTF_8)
                    }
                }
            } finally {
                if (tmp.exists()) {
                    tmp.delete()
                }
            }
        }
    }
}
