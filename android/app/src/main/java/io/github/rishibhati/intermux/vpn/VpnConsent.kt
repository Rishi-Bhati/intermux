package io.github.rishibhati.intermux.vpn

import android.app.Activity
import android.app.AppOpsManager
import android.content.Context
import android.net.VpnService
import android.os.Process
import java.lang.ref.WeakReference

/**
 * The one-time system VPN consent dialog. The UI's activity calls [attach] while it is visible
 * and forwards `onActivityResult` to [onActivityResult].
 *
 * `VpnService.prepare()` is not a question: when the user allowed InterMux before, it makes InterMux
 * the VPN app at once and disconnects the VPN that is running. So only [request] and [takeVpn] call it.
 */
object VpnConsent {
    const val REQUEST_CODE = 0x1A7E

    /** `AppOpsManager.OPSTR_ACTIVATE_VPN`, which the SDK hides; the consent dialog and Always-on set it. */
    private const val OP_ACTIVATE_VPN = "android:activate_vpn"
    private const val KNOWN = "allowed"

    private var activity: WeakReference<Activity>? = null
    private var pending: ((Boolean) -> Unit)? = null

    fun attach(a: Activity) {
        activity = WeakReference(a)
    }

    fun detach(a: Activity) {
        if (activity?.get() === a) activity = null
    }

    /** True while the user has not yet allowed InterMux to be a VPN. Changes nothing: safe to ask at any time. */
    fun missing(context: Context): Boolean {
        val mode = try {
            context.getSystemService(AppOpsManager::class.java)
                ?.unsafeCheckOpNoThrow(OP_ACTIVATE_VPN, Process.myUid(), context.packageName)
        } catch (e: RuntimeException) {
            null
        }
        val missing = VpnStart.consentMissing(mode, known = prefs(context).getBoolean(KNOWN, false))
        if (mode == AppOpsManager.MODE_ALLOWED || mode == AppOpsManager.MODE_IGNORED) remember(context, !missing)
        return missing
    }

    /**
     * Makes InterMux the VPN app, right before the VPN is built. It ends another VPN that is running.
     * False when the permission is missing, or when another app is the Always-on VPN.
     */
    fun takeVpn(context: Context): Boolean = (VpnService.prepare(context) == null).also { if (it) remember(context, true) }

    private fun prefs(context: Context) = context.getSharedPreferences("vpn", Context.MODE_PRIVATE)

    private fun remember(context: Context, allowed: Boolean) {
        val p = prefs(context)
        if (p.getBoolean(KNOWN, false) != allowed) p.edit().putBoolean(KNOWN, allowed).apply()
    }

    /** Shows the dialog. False when there is no visible activity (or it is already open). */
    fun request(context: Context, done: (Boolean) -> Unit): Boolean {
        val intent = VpnService.prepare(context)
        if (intent == null) {
            remember(context, true)
            done(true)
            return true
        }
        val a = activity?.get() ?: return false
        if (pending != null) return false
        pending = done
        try {
            a.startActivityForResult(intent, REQUEST_CODE)
        } catch (e: RuntimeException) {
            pending = null
            return false
        }
        return true
    }

    /** Forward from the activity. True when the result was ours. */
    fun onActivityResult(requestCode: Int, resultCode: Int): Boolean {
        if (requestCode != REQUEST_CODE) return false
        val done = pending
        pending = null
        val allowed = resultCode == Activity.RESULT_OK
        (activity?.get())?.let { remember(it, allowed) }
        done?.invoke(allowed)
        return true
    }
}
