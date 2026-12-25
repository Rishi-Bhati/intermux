package io.github.rishibhati.intermux.update

import io.github.rishibhati.intermux.ui.UpdatesView
import io.github.rishibhati.intermux.vpn.IntermuxVpnService
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetAddress
import java.net.ServerSocket
import kotlin.concurrent.thread

class UpdatesTest {
    private fun file(version: String) = """{"schema": 1, "channels": {"beta": {"version": "$version",
        "notes_url": "https://github.com/Rishi-Bhati/intermux/releases/tag/v$version", "platforms": {"android": {}}}}}""".toByteArray()

    @Test
    fun answersAndSkipsAreRemembered() {
        val now = 1_800_000_000L
        val current = "3.0.0-beta.2.1+a3"
        var state = UpdateState()
        assertNull(state.found(current, 34))
        state = state.answered(file("3.0.0-beta.3"), now)
        val update = state.found(current, 34)!!
        assertEquals("3.0.0-beta.3", "$update")
        assertTrue(state.announces(update))
        // A failure keeps the last answer and counts as today's check.
        for (bad in listOf(null, "<html>".toByteArray())) {
            val next = state.answered(bad, now + 500)
            assertEquals(state.copy(lastTry = now + 500), next)
        }
        val skipped = state.copy(skipped = update.key)
        assertTrue(!skipped.announces(update))
        val newer = skipped.answered(file("3.0.0-beta.4"), now).found(current, 34)!!
        assertTrue("a newer version is announced again", skipped.announces(newer))
        assertTrue(!state.copy(checkOnOpen = false).announces(update))
        assertNull(state.copy(includeBeta = false).found(current, 34))
    }

    @Test
    fun settingsSayWhatHappened() {
        val update = Rules.pick(Rules.parse(file("3.0.0-beta.3"))!!, "android", "3.0.0-beta.2.1", null, 34)
        fun status(update: Update? = null, checking: Boolean = false, failed: Boolean = false, last: Long = 1000, skipped: Boolean = false) =
            UpdatesView.status("3.0.0", update, checking, failed, last, 1300, skipped)
        assertEquals("InterMux 3.0.0" to "Not checked yet", status(last = 0))
        assertEquals("InterMux is up to date" to "Last checked 5 min ago", status())
        assertEquals("Checking…" to "Last checked 5 min ago", status(checking = true))
        assertEquals("Could not check for updates" to "Not checked yet", status(failed = true, last = 0))
        assertEquals("InterMux 3.0.0-beta.3 is available" to "Last checked 5 min ago. You skipped this version.", status(update, skipped = true))
        assertEquals("InterMux 3.0.0-beta.3 is available" to "Could not check just now. Last checked 5 min ago", status(update, failed = true))
    }

    /** InterMux in its own VPN would send the check through a routed network instead of the default one. */
    @Test
    fun interMuxNeverRoutesItself() {
        val own = "io.github.rishibhati.intermux"
        assertEquals(listOf("org.mozilla.firefox"), IntermuxVpnService.allowed(listOf(own, "org.mozilla.firefox"), own))
        assertTrue(IntermuxVpnService.allowed(listOf(own), own).isEmpty())
    }

    /** Answers one request with [reply], [pauseMs] between its parts. */
    private fun ask(vararg reply: ByteArray, pauseMs: Long = 0, timeoutMs: Int = 5000): Pair<ByteArray?, String> {
        ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { server ->
            val request = StringBuilder()
            val thread = thread {
                server.accept().use { socket ->
                    val input = socket.getInputStream()
                    while (!request.endsWith("\r\n\r\n")) request.append(input.read().also { if (it < 0) return@thread }.toChar())
                    try {
                        for (part in reply) {
                            socket.getOutputStream().write(part)
                            Thread.sleep(pauseMs)
                        }
                    } catch (e: java.io.IOException) {
                        // The app gave up.
                    }
                }
            }
            val found = Updates.fetch("http://127.0.0.1:${server.localPort}/update.json", timeoutMs)
            thread.join(5000)
            return found to "$request"
        }
    }

    private fun head(status: String) = "HTTP/1.1 $status\r\nConnection: close\r\n\r\n".toByteArray()

    @Test
    fun theRequestSaysNothingAboutTheUser() {
        val (found, request) = ask(head("200 OK"), "{}".toByteArray())
        assertArrayEquals("{}".toByteArray(), found)
        val lines = request.trim().lines()
        assertEquals("GET /update.json HTTP/1.1", lines.first())
        val names = lines.drop(1).map { it.substringBefore(':').lowercase() }.toSet()
        assertTrue("$names", (names - setOf("user-agent", "accept", "accept-encoding", "host", "connection", "cache-control", "pragma")).isEmpty())
        assertTrue(request, "User-Agent: InterMux\r\n" in request)
    }

    @Test
    fun onlyASmallPlainAnswerCounts() {
        fun body(size: Int) = ByteArray(size) { ' '.code.toByte() }
        assertEquals(Rules.MAX_BYTES, ask(head("200 OK"), body(Rules.MAX_BYTES)).first?.size)
        assertNull(ask(head("200 OK"), body(Rules.MAX_BYTES + 1)).first)
        assertNull(ask(head("404 Not Found"), body(2)).first)
        assertNull(ask(head("302 Found\r\nLocation: http://127.0.0.1:1/"), body(0)).first)
        assertNull(Updates.fetch("http://127.0.0.1:1/", 1000))
        assertNotNull(ask(head("200 OK"), body(2)).first)
    }

    @Test
    fun aSlowServerIsGivenUp() {
        val start = System.nanoTime()
        val parts = Array(20) { " ".toByteArray() }
        assertNull(ask(head("200 OK"), *parts, pauseMs = 50, timeoutMs = 300).first)
        assertTrue(System.nanoTime() - start < 5_000_000_000L)
    }
}
