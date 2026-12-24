package com.bydel.client

import android.content.Context
import android.content.SharedPreferences

/**
 * Android [BydelStorage] backed by [SharedPreferences].
 *
 * Uses `applicationContext` to avoid leaking an `Activity` context and stores
 * Bydel's single JSON state blob under [key] inside [prefsName].
 */
class SharedPreferencesStorage(
    context: Context,
    prefsName: String = DEFAULT_PREFS_NAME,
    private val key: String = DEFAULT_KEY,
) : BydelStorage {

    private val prefs: SharedPreferences =
        context.applicationContext.getSharedPreferences(prefsName, Context.MODE_PRIVATE)

    override fun get(): String? = prefs.getString(key, null)

    override fun set(value: String) {
        prefs.edit().putString(key, value).apply()
    }

    companion object {
        const val DEFAULT_PREFS_NAME: String = "bydel"
        const val DEFAULT_KEY: String = "bydel_state"
    }
}
