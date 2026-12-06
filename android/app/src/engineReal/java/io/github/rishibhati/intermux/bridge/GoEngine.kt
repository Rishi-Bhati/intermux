package io.github.rishibhati.intermux.bridge

import mobile.Mobile

/** The Go engine (gomobile `mobile` package) behind the [Engine] interface. */
class GoEngine : Engine {
    override val kind = "go"

    override fun init(dataDir: String, platform: Platform) {
        Mobile.init(dataDir, object : mobile.Platform {
            override fun applyRoutedApps(packagesJSON: String) = platform.applyRoutedApps(packagesJSON)
            override fun holdNetwork(transport: String, hold: Boolean) = platform.holdNetwork(transport, hold)
            override fun log(level: Long, msg: String) = platform.log(level.toInt(), msg)
            override fun notify(json: String) = platform.notify(json)
            override fun ownerUID(proto: Long, srcIP: String, srcPort: Long, dstIP: String, dstPort: Long): Long =
                platform.ownerUid(proto.toInt(), srcIP, srcPort.toInt(), dstIP, dstPort.toInt()).toLong()
        })
    }

    override fun attachTun(fd: Int, mtu: Int) = Mobile.attachTun(fd.toLong(), mtu.toLong())
    override fun detachTun() = Mobile.detachTun()
    override fun updateNetworks(networksJson: String) = Mobile.updateNetworks(networksJson)
    override fun call(requestJson: String): String = Mobile.call(requestJson)
    override fun version(): String = Mobile.version()
    override fun shutdown() = Mobile.shutdown()
}
