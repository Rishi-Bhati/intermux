package io.github.rishibhati.intermux.net

import org.json.JSONArray
import org.json.JSONObject

/** One Android network as the engine wants to hear about it. Plain data, so it is testable off-device. */
data class NetInfo(
    val handle: Long,
    val transport: String, // wifi | cellular | ethernet | usb | other
    val iface: String,
    val ssid: String?,
    val carrier: String?,
    val addrs: List<String>,
    val dns: List<String>,
    val gateway: String?,
    val metered: Boolean,
    val validated: Boolean,
    val isDefault: Boolean,
    /** Mobile data per SIM (all optional). `simSlot` is 1-based. */
    val subId: Int? = null,
    val simSlot: Int? = null,
    /** `"unavailable"` for a SIM lane without a network (not the default data SIM); `reason` says why. */
    val state: String? = null,
    val reason: String? = null,
    /** A title chosen by the lane builder ("SIM 2 · Airtel", "Ethernet 2"). */
    val titleOverride: String? = null,
) {
    val unavailable: Boolean get() = state == UNAVAILABLE

    /** What the lane is called: a chosen title, else the Wi-Fi name, else the carrier, else the kind. */
    val title: String
        get() = titleOverride?.takeIf { it.isNotBlank() }
            ?: ssid?.takeIf { it.isNotBlank() }
            ?: carrier?.takeIf { it.isNotBlank() }
            ?: when (transport) {
                "wifi" -> "Wi-Fi"
                "cellular" -> "Mobile data"
                "ethernet" -> "Ethernet"
                "usb" -> "USB"
                else -> iface
            }

    companion object {
        const val UNAVAILABLE = "unavailable"
    }
}

/** Builds the networks JSON pushed to the engine (Kotlin -> Go), one object per network. */
object NetworksJson {
    fun build(networks: List<NetInfo>): String {
        val array = JSONArray()
        // Stable order: default first, then Wi-Fi, Ethernet, USB, cellular (a SIM without a network
        // last), other, then by interface.
        val order = mapOf("wifi" to 0, "ethernet" to 1, "usb" to 2, "cellular" to 3)
        val sorted = networks.sortedWith(
            compareBy<NetInfo>(
                { if (it.isDefault) 0 else 1 },
                { order[it.transport] ?: 4 },
                { if (it.unavailable) 1 else 0 },
                { it.iface },
            ),
        )
        for (n in sorted) {
            val o = JSONObject()
                .put("id", n.iface)
                .put("handle", n.handle)
                .put("transport", n.transport)
                .put("iface", n.iface)
                .put("ssid", n.ssid ?: JSONObject.NULL)
                .put("carrier", n.carrier ?: JSONObject.NULL)
                .put("title", n.title)
                .put("addrs", JSONArray(n.addrs))
                .put("dns", JSONArray(n.dns))
                .put("gateway", n.gateway ?: JSONObject.NULL)
                .put("metered", n.metered)
                .put("validated", n.validated)
                .put("default", n.isDefault)
            // Per-SIM fields are optional for every peer: only written when there is something to say.
            n.subId?.let { o.put("sub_id", it) }
            n.simSlot?.let { o.put("sim_slot", it) }
            n.state?.let { o.put("state", it) }
            n.reason?.let { o.put("reason", it) }
            array.put(o)
        }
        return array.toString()
    }

    /** Strips the quotes Android puts around an SSID and the placeholder it uses when it may not tell. */
    fun cleanSsid(raw: String?): String? {
        if (raw == null) return null
        var s = raw
        if (s.length >= 2 && s.startsWith("\"") && s.endsWith("\"")) s = s.substring(1, s.length - 1)
        if (s.isBlank() || s == "<unknown ssid>" || s == "0x") return null
        return s
    }

    /** `192.168.1.5/24` from an address and a prefix; drops the zone a link-local address carries. */
    fun cidr(host: String, prefix: Int): String = host.substringBefore('%') + "/" + prefix
}
