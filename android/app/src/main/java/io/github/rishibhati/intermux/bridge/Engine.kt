package io.github.rishibhati.intermux.bridge

/** What the engine asks of Android. Mirrors the Go `Platform` interface of the `mobile` package. */
interface Platform {
    /** Owner UID of a flow, or -1 when unknown. `proto` is 6 (TCP) or 17 (UDP). */
    fun ownerUid(proto: Int, srcIp: String, srcPort: Int, dstIp: String, dstPort: Int): Int

    /** (Re)establish the VPN with exactly these allowed apps and attach the tun; `[]` stops the VPN. */
    fun applyRoutedApps(packagesJson: String)

    /** Keep a network of this kind up (`requestNetwork`) or let it go. */
    fun holdNetwork(transport: String, hold: Boolean)

    fun notify(json: String)

    fun log(level: Int, msg: String)
}

/** Everything the app calls on the engine. Mirrors the gomobile surface of package `mobile`. */
interface Engine {
    /** "go", "fake" or "none". */
    val kind: String

    fun init(dataDir: String, platform: Platform)

    fun attachTun(fd: Int, mtu: Int)

    fun detachTun()

    fun updateNetworks(networksJson: String)

    /** `{"op":..,"args":{..}}` in, `{"ok":true,"result":..}` or `{"ok":false,"error":..,"code":..}` out. */
    fun call(requestJson: String): String

    fun version(): String

    fun shutdown()
}
