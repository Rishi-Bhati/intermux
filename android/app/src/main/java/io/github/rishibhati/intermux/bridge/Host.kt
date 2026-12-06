package io.github.rishibhati.intermux.bridge

import org.json.JSONArray
import org.json.JSONObject

/** What the [Bridge] needs from Android itself. Faked in unit tests. */
interface Host {
    /** Launcher apps in the shape of the desktop `apps` op. */
    fun apps(): JSONArray

    fun resolveApp(pkg: String): JSONObject?

    /** UID of an installed package, or -1. */
    fun uid(pkg: String): Int

    fun launch(pkg: String): Boolean

    /** True while the system VPN consent has not been given. */
    fun needsSetup(): Boolean

    /**
     * Starts the system VPN consent dialog. `done(true)` when granted, `done(false)` when refused.
     * Returns false when there is no activity to show it in (then `done` is not called).
     */
    fun requestSetup(done: (granted: Boolean) -> Unit): Boolean

    /** Writes a zip report and returns its absolute path. */
    fun saveReport(snapshotJson: String): String

    /** Opens the share sheet for a saved report (the latest when `path` is null). False if there is none. */
    fun shareReport(path: String?): Boolean

    /** Opens the share sheet for the app log. False when there is no log yet. */
    fun shareLog(): Boolean

    /** `ok`, `needs_permission` or `unsupported`: can the app read the SIM list. */
    fun simDetails(): String

    /**
     * Asks for the phone permission (SIM list and names). `done(true)` when granted. Returns false
     * when there is no visible activity to show the system dialog (then `done` is not called).
     */
    fun requestSimDetails(done: (granted: Boolean) -> Unit): Boolean

    fun vpnActive(): Boolean

    fun otherVpn(): Boolean
}
