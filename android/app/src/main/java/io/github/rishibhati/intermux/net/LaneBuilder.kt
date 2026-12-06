package io.github.rishibhati.intermux.net

/** One active SIM as Android lists it (needs the phone permission). `slotIndex` is 0-based. */
data class SimInfo(val subId: Int, val slotIndex: Int, val carrier: String?)

/**
 * What Android says about the SIMs right now.
 *
 * `details` is `"ok"` (the SIM list is readable), `"needs_permission"` (the user has not allowed it
 * yet) or `"unsupported"` (no telephony). `defaultSubId` is the default data SIM (readable without
 * the permission), or a negative number. `oneDataModem` is true when the phone can use mobile data
 * from one SIM at a time, which is nearly every phone.
 */
data class SimState(
    val details: String,
    val sims: List<SimInfo> = emptyList(),
    val defaultSubId: Int = -1,
    val oneDataModem: Boolean = true,
) {
    companion object {
        const val OK = "ok"
        const val NEEDS_PERMISSION = "needs_permission"
        const val UNSUPPORTED = "unsupported"
    }
}

/** Where the SIM facts come from; faked in unit tests. */
interface SimSource {
    fun read(): SimState
}

/**
 * Turns the raw networks Android reports into the lanes the engine is told about: mobile data
 * gets a SIM title and subscription, a SIM that is not the default data SIM gets a lane of its own
 * (unavailable, with the reason), and several Ethernet or USB networks get numbers. Plain data in,
 * plain data out, so it is tested off-device.
 */
object LaneBuilder {
    /** The interface name (and lane id) of a SIM that has no network: `sim<subId>`. */
    fun simLaneName(subId: Int) = "sim$subId"

    fun build(nets: List<NetInfo>, sim: SimState): List<NetInfo> {
        val liveCells = nets.count { it.transport == "cellular" }
        val usable = sim.details == SimState.OK
        val multi = usable && sim.sims.size >= 2
        val byId = sim.sims.associateBy { it.subId }
        val live = HashSet<Int>()
        val out = ArrayList<NetInfo>(nets.size + 1)
        for (n in nets) {
            if (n.transport != "cellular") {
                out.add(n)
                continue
            }
            // The network's own subscription, else the default data SIM when it is the only one up.
            val subId = n.subId ?: sim.defaultSubId.takeIf { valid(it) && liveCells == 1 }
            if (subId == null) {
                out.add(n)
                continue
            }
            live.add(subId)
            val info = byId[subId]
            val carrier = n.carrier?.takeIf { it.isNotBlank() } ?: info?.carrier?.takeIf { it.isNotBlank() }
            val slot = info?.let { it.slotIndex + 1 }
            out.add(
                n.copy(
                    subId = subId,
                    simSlot = slot,
                    carrier = carrier,
                    titleOverride = if (multi && slot != null) simTitle(slot, carrier) else null,
                ),
            )
        }
        if (usable && valid(sim.defaultSubId)) {
            for (info in sim.sims.sortedBy { it.slotIndex }) {
                if (info.subId == sim.defaultSubId || info.subId in live) continue
                out.add(placeholder(info, sim.oneDataModem))
            }
        }
        return number(out)
    }

    /** "SIM 2 · Airtel", or "SIM 2" when the carrier is not known. */
    fun simTitle(slot: Int, carrier: String?): String =
        if (carrier.isNullOrBlank()) "SIM $slot" else "SIM $slot · $carrier"

    fun reason(slot: Int, carrier: String?, oneDataModem: Boolean): String {
        val base = "${simTitle(slot, carrier)} is not the default data SIM. " +
            "Apps routed here wait until you set it for mobile data in Android settings."
        return if (oneDataModem) "$base This phone uses mobile data from one SIM at a time." else base
    }

    private fun placeholder(info: SimInfo, oneDataModem: Boolean): NetInfo {
        val slot = info.slotIndex + 1
        val carrier = info.carrier?.takeIf { it.isNotBlank() }
        return NetInfo(
            handle = 0L, transport = "cellular", iface = simLaneName(info.subId), ssid = null, carrier = carrier,
            addrs = emptyList(), dns = emptyList(), gateway = null, metered = true, validated = false, isDefault = false,
            subId = info.subId, simSlot = slot, state = NetInfo.UNAVAILABLE,
            reason = reason(slot, carrier, oneDataModem), titleOverride = simTitle(slot, carrier),
        )
    }

    /** Several Ethernet (or USB) networks are told apart by number, in interface order. */
    private fun number(nets: List<NetInfo>): List<NetInfo> {
        var result = nets
        for ((transport, word) in listOf("ethernet" to "Ethernet", "usb" to "USB")) {
            val same = result.filter { it.transport == transport }.sortedBy { it.iface }
            if (same.size < 2) continue
            val titles = same.mapIndexed { i, n -> n.iface to "$word ${i + 1}" }.toMap()
            result = result.map { n -> if (n.transport == transport) n.copy(titleOverride = titles[n.iface]) else n }
        }
        return result
    }

    private fun valid(subId: Int) = subId >= 0 && subId != Int.MAX_VALUE
}
