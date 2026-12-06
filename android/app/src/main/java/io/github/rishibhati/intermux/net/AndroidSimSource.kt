package io.github.rishibhati.intermux.net

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.telephony.SubscriptionManager

/**
 * Reads the SIM facts from the platform. The default data SIM is readable by any app; the list of
 * active SIMs (slot, carrier name) needs `READ_PHONE_STATE`, which the app only asks for when the
 * user turns the SIM lanes on (see [SimPermission]).
 */
class AndroidSimSource(private val context: Context) : SimSource {
    fun hasPermission(): Boolean =
        context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED

    @SuppressLint("MissingPermission") // checked with hasPermission() just below
    override fun read(): SimState {
        if (!context.packageManager.hasSystemFeature(PackageManager.FEATURE_TELEPHONY)) {
            return SimState(SimState.UNSUPPORTED)
        }
        val defaultSub = try {
            SubscriptionManager.getDefaultDataSubscriptionId()
        } catch (e: RuntimeException) {
            -1
        }
        if (!hasPermission()) return SimState(SimState.NEEDS_PERMISSION, defaultSubId = defaultSub)
        val list = try {
            context.getSystemService(SubscriptionManager::class.java)?.activeSubscriptionInfoList
        } catch (e: RuntimeException) {
            null // permission revoked between the check and the call
        } ?: emptyList()
        val sims = list.map { SimInfo(it.subscriptionId, it.simSlotIndex, it.carrierName?.toString()) }
        // Android has no public way to ask how many modems can carry data at once; nearly every
        // phone uses one SIM for mobile data at a time (research: dual-active data is rare).
        return SimState(SimState.OK, sims, defaultSub, oneDataModem = true)
    }
}
