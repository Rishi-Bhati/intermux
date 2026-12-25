package io.github.rishibhati.intermux.bridge

import io.github.rishibhati.intermux.AppLog
import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The cleaning cases that the Linux, Windows and Android tests share, and whole reports. */
class CleanerTest {
    private val shared = JSONObject(File(System.getProperty("intermux.reportCases")!!).readText())

    private fun strings(case: JSONObject, key: String): List<String> =
        case.optJSONArray(key)?.let { a -> List(a.length()) { a.getString(it) } } ?: emptyList()

    private fun cleaner(case: JSONObject) = Cleaner(
        case.optString("home"), strings(case, "users"), strings(case, "hosts"), strings(case, "networks"), strings(case, "carriers"),
    )

    private fun each(kind: String, check: (JSONObject) -> Unit) {
        val cases = shared.getJSONArray(kind)
        assertTrue(cases.length() > 0)
        for (i in 0 until cases.length()) check(cases.getJSONObject(i))
    }

    @Test fun sharedTexts() = each("texts") { case ->
        val cleaner = cleaner(case)
        strings(case, "in").forEach(cleaner::learn)
        assertEquals(case.getString("name"), strings(case, "out"), strings(case, "in").map(cleaner::clean))
    }

    @Test fun sharedFileNames() = each("file_names") { case ->
        val cleaner = cleaner(case)
        assertEquals(case.getString("name"), strings(case, "out"), strings(case, "in").map(cleaner::fileName))
    }

    @Test fun sharedDocuments() = each("json") { case ->
        val cleaner = cleaner(case)
        val documents = case.getJSONArray("in")
        for (i in 0 until documents.length()) cleaner.learnJson(documents.get(i))
        val out = JSONArray()
        for (i in 0 until documents.length()) out.put(cleaner.cleanJson(documents.get(i)))
        assertEquals(case.getString("name"), plain(case.getJSONArray("out")), plain(out))
    }

    /** Maps and lists, which compare without the order of keys. */
    private fun plain(value: Any?): Any? = when (value) {
        is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
        is JSONArray -> List(value.length()) { plain(value.get(it)) }
        else -> value.toString()
    }

    @Test(timeout = 60_000) fun aLongTextDoesNotHangTheReport() {
        val size = 256 * 1024
        val pieces = listOf(
            "x", "a", "1", ":", "\\", "@", "token=\"\\", "/Users/", "a@", "1.", "a.", "aa:", "eyJa.", "a@a.",
            "ssid=", "eyJ-", "eyJ.", "%2Fhome%2F", "%2F", "/media/", "0200.",
        )
        val texts = pieces.map { it.repeat(size / it.length) } +
            (0 until size / 20).joinToString("") { "ssid=name$it name$it\n" } +
            (0 until size / 32).joinToString("") { "notice: name$it is gone\n" }
        for (text in texts) {
            val began = System.nanoTime()
            Cleaner(users = listOf("mira")).run { learn(text); clean(text) }
            val seconds = (System.nanoTime() - began) / 1_000_000_000
            assertTrue("${text.take(20)}: $seconds s", seconds < 10)
        }
    }

    @Test fun namesBeyondTheLimitAreStillReplacedAfterTheirKey() {
        val text = "ssid=null;".repeat(500) + (0 until 500).joinToString("") { "ssid=name$it;" }
        val cleaner = Cleaner(networks = listOf("Den"))
        cleaner.learn(text)
        assertFalse("name" in cleaner.clean(text))
        assertEquals("NETWORK-501 NETWORK-2 name499", cleaner.clean("Den name1 name499"))
    }

    private val snapshot = """{"ok":true,"result":{"interfaces":[
        {"name":"wlan0","kind":"wifi","ssid":"Blaue Tuer","title":"Blaue Tuer","ipv4":"192.0.2.10/24","carrier":null},
        {"name":"rmnet1","kind":"cellular","ssid":null,"title":"SIM 2 · Testel","carrier":"Testel"}],
        "notices":[{"id":1,"text":"Alte Muehle is gone. Chat now uses the default network."}]}}"""
    private val networks = """[{"id":"wlan0","transport":"wifi","iface":"wlan0","ssid":"Blaue Tuer","addrs":["192.0.2.10/24","2001:db8::5/64"]}]"""
    private val log = "10-13 12:00:00.000 I notice: Hinterhof is back. Chat is routed through it again.\n" +
        "10-13 12:00:01.000 W cannot reach 192.0.2.10 on Blaue Tuer (Mira's Phone), was on Alte Muehle\n"

    private val secrets = listOf("Blaue", "Testel", "Muehle", "Hinterhof", "192.0.2", "2001:db8", "Mira")

    @Test fun nothingPersonalIsLeftInAReport() {
        val files = Reports.cleaned(
            Cleaner(hosts = listOf("Mira's Phone")),
            listOf(
                ReportPart("app.log", log),
                ReportPart("engine/x-192.0.2.10.log", "Testel"),
                ReportPart("engine/y.log", missing = "could not read it: 192.0.2.10"),
                ReportPart("snapshot.json", snapshot, json = true),
                ReportPart("networks.json", networks, json = true),
                ReportPart("system.txt", "InterMux 3 on Android 16 (API 36, Pixel 8)"),
            ),
        ).toMap()
        for ((name, text) in files) for (secret in secrets) assertFalse("$secret in $name: $text", secret in name + text)
        // The same address and the same network are recognisable in every file.
        assertTrue(files.getValue("app.log"), files.getValue("app.log").endsWith("cannot reach IPv4-1 on NETWORK-2 (HOST), was on NETWORK-3\n"))
        val wifi = JSONObject(files.getValue("snapshot.json")).getJSONObject("result").getJSONArray("interfaces").getJSONObject(0)
        assertEquals("NETWORK-2", wifi.getString("ssid"))
        assertEquals("IPv4-1/24", wifi.getString("ipv4"))
        assertEquals("CARRIER-1", files.getValue("engine/x-IPv4-1.log"))
        assertTrue("engine/y.log: could not read it: IPv4-1" in files.getValue("left-out.txt"))
        assertEquals("InterMux 3 on Android 16 (API 36, Pixel 8)", files.getValue("system.txt"))
    }

    @Test fun theSharedLogIsCleanedWithTheNamesOfTheNetworks() {
        val known = listOf(ReportPart("", snapshot, json = true), ReportPart("", networks, json = true))
        val text = Reports.cleaned(Cleaner(hosts = listOf("Mira's Phone")), known + ReportPart("intermux-log.txt", log)).last().second
        for (secret in secrets) assertFalse(text, secret in text)
        assertTrue(text, "notice: NETWORK-" in text)
    }

    @Test fun aLogIsCutAtALine() {
        assertEquals("two\n", String(AppLog.lastLines("addr 192.0.2.10\ntwo\n".toByteArray(), 8)))
        assertEquals("one\n", String(AppLog.lastLines("one\n".toByteArray(), 8)))
    }
}
