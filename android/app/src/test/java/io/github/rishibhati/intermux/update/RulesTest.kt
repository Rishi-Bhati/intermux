package io.github.rishibhati.intermux.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/** The shared rules in tests/data/update-vectors.json, which the desktop and command line tests read too. */
class RulesTest {
    private fun repoFile(path: String): File {
        var dir: File? = File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null) {
            File(dir, path).takeIf { it.isFile }?.let { return it }
            dir = dir.parentFile
        }
        error("$path not found")
    }

    private val vectors = StrictJson.parse(repoFile("tests/data/update-vectors.json").readBytes()) as Map<*, *>

    private fun list(name: String, from: Map<*, *> = vectors): List<*> = (from[name] as List<*>).also { assertTrue(name, it.isNotEmpty()) }
    private fun cases(name: String) = list(name).map { it as Map<*, *> }
    private fun version(text: Any?) = Version.parse(text as String) ?: error("$text is a version")

    /** Writes a parsed document back as JSON. */
    private fun json(value: Any?): String = when (value) {
        is Map<*, *> -> value.entries.joinToString(",", "{", "}") { "${json(it.key)}:${json(it.value)}" }
        is List<*> -> value.joinToString(",", "[", "]") { json(it) }
        is String -> value.map { if (it in ' '..'~' && it != '"' && it != '\\') "$it" else "\\u%04x".format(it.code) }.joinToString("", "\"", "\"")
        else -> "$value"
    }

    /** The bytes of an accepted or rejected document. */
    private fun bytes(case: Map<*, *>): ByteArray {
        val data = when {
            "raw" in case -> (case["raw"] as String).toByteArray()
            "hex" in case -> (case["hex"] as String).chunked(2).map { it.toInt(16).toByte() }.toByteArray()
            "repeat" in case -> (case["repeat"] as List<*>).let { (text, n) -> (text as String).repeat((n as Long).toInt()) }.toByteArray()
            else -> json(case["json"]).toByteArray()
        }
        val size = (case["pad_to"] as Long?)?.toInt() ?: data.size
        return data + ByteArray(size - data.size) { ' '.code.toByte() }
    }

    @Test
    fun versions() {
        for (case in cases("versions")) {
            val (version, build) = version(case["text"])
            assertEquals("$case", case["version"], "$version")
            assertEquals("$case", case["beta"], version.beta)
            assertEquals("$case", case["build"], build.toLong())
        }
        for (text in list("not_versions")) assertNull("$text", Version.parse(text as String))
        for ((a, b) in list("ascending").zipWithNext()) assertTrue("$a < $b", version(a).first < version(b).first)
        for (pair in list("same")) {
            val (a, b) = pair as List<*>
            assertEquals(version(a).first, version(b).first)
        }
    }

    @Test
    fun linksAndText() {
        val links = vectors["links"] as Map<*, *>
        for (url in list("good", links)) assertTrue("$url", Rules.allowedLink(url as String))
        for (url in list("bad", links)) assertTrue("$url", !Rules.allowedLink(url as String))
        for (case in cases("text")) assertEquals(case["out"], Rules.plainText(case["in"] as String))
    }

    @Test
    fun hostileFilesAreRefused() {
        for (case in cases("accepted")) assertNotNull("${case["name"]}", Rules.parse(bytes(case)))
        for (case in cases("rejected")) assertNull("${case["name"]}", Rules.parse(bytes(case)))
        assertNotNull("update.json", Rules.parse(repoFile("update.json").readBytes()))
    }

    @Test
    fun offers() {
        val manifests = vectors["manifests"] as Map<*, *>
        for (case in cases("picks")) {
            val channels = Rules.parse(json(manifests[case["manifest"]]).toByteArray()) ?: error("a valid manifest")
            val found = Rules.pick(channels, case["platform"] as String, case["current"] as String, case["include_beta"] as Boolean?, (case["sdk"] as Long).toInt())
            assertEquals("${case["name"]}", case["offer"], found?.key)
        }
        for (case in cases("due")) {
            assertEquals("${case["name"]}", case["due"], Rules.due(case["on"] as Boolean, case["last_try"] as Long, case["now"] as Long))
        }
    }
}
