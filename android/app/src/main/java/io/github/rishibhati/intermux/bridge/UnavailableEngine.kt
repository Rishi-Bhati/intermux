package io.github.rishibhati.intermux.bridge

/** Stands in when no engine is compiled in: every op answers `engine_unavailable`. */
class UnavailableEngine : Engine {
    override val kind = "none"
    override fun init(dataDir: String, platform: Platform) {}
    override fun attachTun(fd: Int, mtu: Int) {
        throw IllegalStateException("no engine in this build")
    }
    override fun detachTun() {}
    override fun updateNetworks(networksJson: String) {}
    override fun call(requestJson: String): String =
        Reply.error(Reply.ENGINE_MISSING, "The InterMux engine is not part of this build.")
    override fun version(): String = "none"
    override fun shutdown() {}
}
