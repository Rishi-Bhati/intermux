package io.github.rishibhati.intermux.net

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import java.lang.ref.WeakReference

/**
 * The phone permission that lets InterMux read the SIM list and carrier names. It is asked for
 * only when the UI calls `request_sim_details`, never at start. The UI's activity calls [attach]
 * while it is visible and forwards `onRequestPermissionsResult` to [onResult].
 */
object SimPermission {
    const val REQUEST_CODE = 0x51D5

    private var activity: WeakReference<Activity>? = null
    private var pending: ((Boolean) -> Unit)? = null

    fun attach(a: Activity) {
        activity = WeakReference(a)
    }

    fun detach(a: Activity) {
        if (activity?.get() === a) activity = null
    }

    fun granted(context: Context): Boolean =
        context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED

    /** Shows the system dialog. False when there is no visible activity (or one is already open). */
    fun request(context: Context, done: (Boolean) -> Unit): Boolean {
        if (granted(context)) {
            done(true)
            return true
        }
        val a = activity?.get() ?: return false
        if (pending != null) return false
        pending = done
        try {
            a.requestPermissions(arrayOf(Manifest.permission.READ_PHONE_STATE), REQUEST_CODE)
        } catch (e: RuntimeException) {
            pending = null
            return false
        }
        return true
    }

    /** Forward from the activity. True when the result was ours. */
    fun onResult(requestCode: Int, permissions: Array<out String>, results: IntArray): Boolean {
        if (requestCode != REQUEST_CODE) return false
        val done = pending
        pending = null
        val index = permissions.indexOf(Manifest.permission.READ_PHONE_STATE)
        done?.invoke(index >= 0 && index < results.size && results[index] == PackageManager.PERMISSION_GRANTED)
        return true
    }
}
