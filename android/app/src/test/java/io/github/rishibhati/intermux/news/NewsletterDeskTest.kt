package io.github.rishibhati.intermux.news

import com.bydel.client.BydelHttpClient
import com.bydel.client.BydelHttpException
import com.bydel.client.BydelHttpRequest
import com.bydel.client.BydelHttpResponse
import com.bydel.client.MemoryStorage
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NewsletterDeskTest {
    private val url = Newsletter.PROJECT_URL
    private val storage = MemoryStorage()
    private val answers = ArrayDeque<Pair<Int, String>>()
    private val asked = ArrayList<BydelHttpRequest>()
    private val opened = ArrayList<String>()
    private val http = BydelHttpClient { request ->
        asked.add(request)
        val (status, body) = answers.removeFirstOrNull() ?: throw BydelHttpException("offline")
        BydelHttpResponse(status, emptyMap(), body)
    }

    private fun desk() = NewsletterDesk(url, "3.0.0-beta.2.1", storage, http) { opened.add(it) }
    private fun say(status: Int, body: String) { answers.add(status to body) }
    private fun kept() = storage.snapshot().orEmpty()

    @Test
    fun neverAsksBeforeTheServerSaysSignUpIsOpen() {
        val desk = desk()
        assertFalse(desk.update().mayAsk)
        say(404, """{"ok":false,"error":"unknown_project"}""")
        assertFalse(desk.refresh(false).mayAsk)
        say(200, """{"ok":true,"project":{"public_signup":false}}""")
        assertFalse(desk.refresh(true).mayAsk)
        say(200, """{"ok":true,"project":{"public_signup":true}}""")
        assertTrue(desk.refresh(true).mayAsk)
        assertEquals(List(3) { "$url/v1/config" }, asked.map { it.url })
    }

    @Test
    fun sendsOnlyWhatItNeedsAndWaitsForTheEmail() {
        val desk = desk()
        say(200, """{"ok":true,"next":"check_email"}""")
        assertEquals(NewsUpdate(Stage.CONFIRM, false), desk.subscribe(" you@example.com ", " "))
        val body = JSONObject(asked.single().body!!)
        assertEquals(setOf("email", "install_id", "platform", "version", "build_channel"), body.keys().asSequence().toSet())
        assertEquals("you@example.com", body.getString("email"))
        assertEquals("android", body.getString("platform"))
        assertEquals("beta", body.getString("build_channel"))
        assertFalse("the address is not kept", kept().contains("example.com"))
        say(200, """{"ok":true}""")
        say(200, """{"ok":true,"state":"subscribed","channel":"beta"}""")
        assertEquals(Stage.SUBSCRIBED, desk.refresh(true).stage)
    }

    @Test
    fun anOfflineSignUpIsKeptAndCanBeCancelled() {
        assertEquals(NewsUpdate(Stage.QUEUED, false), desk().subscribe("you@example.com", "Sam"))
        val desk = desk()
        assertEquals(Stage.QUEUED, desk.update().stage)
        assertEquals(Stage.OFF, desk.cancel().stage)
        assertFalse(kept().contains("example.com") || kept().contains("Sam"))
        asked.clear()
        say(200, """{"ok":true,"project":{"public_signup":true}}""")
        assertFalse("cancelling was an answer", desk.refresh(true).mayAsk)
        assertEquals(listOf("$url/v1/config"), asked.map { it.url })
    }

    @Test
    fun anOfflineSignUpGoesOutLater() {
        val desk = desk()
        desk.subscribe("you@example.com", "")
        say(200, """{"ok":true,"next":"check_email"}""")
        assertEquals(Stage.CONFIRM, desk.refresh(true).stage)
        assertFalse(kept().contains("example.com"))
    }

    @Test
    fun theBrowserCheckOpensOnlyTheProjectsOwnPage() {
        val desk = desk()
        val page = "$url/subscribe?from=app"
        say(403, """{"ok":false,"error":"challenge_required","challenge_url":"$page"}""")
        assertEquals(NewsUpdate(Stage.BROWSER, false), desk.subscribe("you@example.com", ""))
        say(403, """{"ok":false,"error":"challenge_required","challenge_url":"https://evil.example/x"}""")
        assertTrue(desk.subscribe("you@example.com", "").error != null)
        assertEquals(listOf(page), opened)
    }

    @Test
    fun refusalsAreExplainedInWords() {
        val desk = desk()
        for ((code, words) in listOf("disposable_email" to "can't be used", "unknown_project" to "isn't open",
            "signup_closed" to "isn't open", "something_new" to "Try again later")) {
            say(400, """{"ok":false,"error":"$code"}""")
            val update = desk.subscribe("you@example.com", "")
            assertEquals(Stage.OFF, update.stage)
            assertTrue(update.error!!, update.error!!.contains(words) && !update.error!!.contains(code))
        }
    }

    @Test
    fun aCardLeftUnansweredIsMaybeLaterAndNeverIsFinal() {
        say(200, """{"ok":true}""")
        val desk = desk()
        assertTrue(desk.refresh(false).mayAsk)
        desk.shown()
        assertFalse(desk().update().mayAsk)
        assertEquals("later", JSONObject(kept()).getString("state"))
        desk().never()
        assertFalse(desk().update().mayAsk)
        assertEquals("never", JSONObject(kept()).getString("state"))
    }

    @Test
    fun asksOncePerReleaseAndOnlyWhenUseful() {
        val v = "3.0.0-beta.2.1"
        assertTrue(NewsRules.ready(3, true, Stage.OFF, null, v))
        assertTrue(NewsRules.ready(9, true, Stage.OFF, "2.9", v))
        assertFalse(NewsRules.ready(2, true, Stage.OFF, null, v))
        assertFalse(NewsRules.ready(3, false, Stage.OFF, null, v))
        assertFalse(NewsRules.ready(3, true, Stage.CONFIRM, null, v))
        assertFalse(NewsRules.ready(3, true, Stage.OFF, "3.0", v))
        assertEquals("4.0", NewsRules.release("4.0.2+a3"))
    }

    @Test
    fun addressesAreCheckedLoosely() {
        for (good in listOf("you@example.com", " a+b@mail.example.co.uk ")) assertTrue(good, NewsRules.plausibleEmail(good))
        for (bad in listOf("", "you", "you@", "@example.com", "you@example", "a b@example.com", "a@b@c.com", "a@.com", "a@b."))
            assertFalse(bad, NewsRules.plausibleEmail(bad))
        assertNull(desk().update().error)
    }
}
