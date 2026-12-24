package com.bydel.client

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri

/**
 * Convenience helpers for using [Bydel] on Android with zero dependencies
 * outside the Android framework SDK.
 */
object BydelAndroid {

    /**
     * Returns an `openUrl` handler that launches `ACTION_VIEW` for a
     * `challenge_required` URL in the user's browser.
     *
     * Refuses any URL that is not `https:` (or loopback `http:`), contains
     * userinfo, or — when [projectUrl] is provided — does not match the
     * configured Bydel project's origin.
     */
    @JvmStatic
    @JvmOverloads
    fun openChallengeUrl(context: Context, projectUrl: String? = null): (String) -> Unit {
        val appContext = context.applicationContext
        return { url ->
            if (Bydel.isSafeChallengeUrl(url, projectUrl)) {
                val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
                if (context !is Activity) {
                    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                val target = if (context is Activity) context else appContext
                runCatching { target.startActivity(intent) }
            }
        }
    }

    /**
     * Creates a [Bydel] client pre-configured with [SharedPreferencesStorage],
     * `platform = "android"`, the app's `versionName`, and [openChallengeUrl].
     */
    @JvmStatic
    @JvmOverloads
    fun create(
        context: Context,
        projectUrl: String,
        platform: String = "android",
        version: String? = readVersionName(context),
        buildChannel: BuildChannel? = null,
        events: Boolean = true,
        prefsName: String = SharedPreferencesStorage.DEFAULT_PREFS_NAME,
        key: String = SharedPreferencesStorage.DEFAULT_KEY,
        http: BydelHttpClient = HttpUrlConnectionClient(),
        openUrl: ((String) -> Unit)? = openChallengeUrl(context, projectUrl),
    ): Bydel = Bydel(
        BydelConfig(
            projectUrl = projectUrl,
            platform = platform,
            version = version,
            buildChannel = buildChannel,
            storage = SharedPreferencesStorage(context, prefsName, key),
            events = events,
            openUrl = openUrl,
            http = http,
        ),
    )

    @Suppress("DEPRECATION")
    private fun readVersionName(context: Context): String? = runCatching {
        context.applicationContext.packageManager
            .getPackageInfo(context.applicationContext.packageName, 0)
            .versionName
    }.getOrNull()
}
