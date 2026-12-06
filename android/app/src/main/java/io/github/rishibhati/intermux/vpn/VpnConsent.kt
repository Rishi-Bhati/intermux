package io.github.rishibhati.intermux.vpn

import android.app.Activity
import android.content.Context
import android.net.VpnService
import java.lang.ref.WeakReference

/**
 * The one-time system VPN consent dialog. The UI's activity calls [attach] while it is visible
 * and forwards `onActivityResult` to [onActivityResult].
 */
object VpnConsent {
    const val REQUEST_CODE = 0x1A7E

    private var activity: WeakReference<Activity>? = null
    private var pending: ((Boolean) -> Unit)? = null

    fun attach(a: Activity) {
        activity = WeakReference(a)
    }

    fun detach(a: Activity) {
        if (activity?.get() === a) activity = null
    }

    /** True while the user has not yet allowed InterMux to be a VPN. */
    fun missing(context: Context): Boolean = VpnService.prepare(context) != null

    /** Shows the dialog. False when there is no visible activity (or it is already open). */
    fun request(context: Context, done: (Boolean) -> Unit): Boolean {
        val intent = VpnService.prepare(context)
        if (intent == null) {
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
        done?.invoke(resultCode == Activity.RESULT_OK)
        return true
    }
}
