package io.github.rishibhati.intermux.news

import com.bydel.client.HttpUrlConnectionClient
import com.bydel.client.MemoryStorage
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test

/**
 * Against a running local Bydel server with the real HTTP client:
 * `INTERMUX_NEWSLETTER_URL=http://127.0.0.1:8795/p/intermux ./gradlew testDebugUnitTest --tests '*NewsletterDeskLiveTest'`
 */
class NewsletterDeskLiveTest {
    @Test
    fun liveServerFlow() {
        val url = System.getenv("INTERMUX_NEWSLETTER_URL")?.trim().orEmpty()
        assumeTrue("INTERMUX_NEWSLETTER_URL not set", url.isNotEmpty())
        val email = System.getenv("INTERMUX_NEWSLETTER_EMAIL")?.trim().orEmpty()
            .ifEmpty { "kotlin-live@example.com" }

        val storage = MemoryStorage()
        val meta = MemoryStorage()
        val wishes = MemoryStorage()
        val unfinished = UnfinishedStore(wishes)
        val http = HttpUrlConnectionClient(15_000, 15_000)
        val opened = ArrayList<String>()
        val desk = { NewsletterDesk(url, "3.0.0-rc.1", storage, http, unfinished, { opened.add(it) }, meta) }

        val first = desk()
        assertTrue("config should allow asking", first.refresh(false).mayAsk)

        val sub1 = first.subscribe(email, "Kotlin Live")
        assertNull(sub1.error)
        assertEquals(Stage.CONFIRM, sub1.stage)
        val token1 = JSONObject(storage.snapshot()!!).getString("signup_token")
        assertTrue(token1.isNotEmpty())

        // Second sign-up reuses signup_token.
        val sub2 = first.subscribe(email, "Kotlin Live")
        assertNull(sub2.error)
        assertEquals(Stage.CONFIRM, sub2.stage)

        // Restart remembers state and checks status cleanly.
        val restarted = desk()
        assertEquals(Stage.CONFIRM, restarted.update().stage)
        assertEquals(Stage.CONFIRM, restarted.refresh(true).stage)

        // Unsubscribe via POST /v1/unsubscribe clears token and intent.
        val ended = restarted.cancel()
        assertEquals(Stage.OFF, ended.stage)
        assertFalse(ended.cancelQueued)
        assertTrue(JSONObject(storage.snapshot()!!).isNull("signup_token"))
        assertNull(unfinished.get())
    }
}
