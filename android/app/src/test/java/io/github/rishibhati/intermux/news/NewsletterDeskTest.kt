package io.github.rishibhati.intermux.news

import com.bydel.client.BydelHttpClient
import com.bydel.client.BydelHttpException
import com.bydel.client.BydelHttpRequest
import com.bydel.client.BydelHttpResponse
import com.bydel.client.MemoryStorage
import io.github.rishibhati.intermux.update.UpdateState
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NewsletterDeskTest {
    private val url = Newsletter.PROJECT_URL
    private val storage = MemoryStorage()
    private val wishes = MemoryStorage()
    private val unfinished = UnfinishedStore(wishes)
    private val answers = ArrayDeque<Pair<Int, String>>()
    private val asked = ArrayList<BydelHttpRequest>()
    private val opened = ArrayList<String>()
    private val http = BydelHttpClient { request ->
        asked.add(request)
        val (status, body) = answers.removeFirstOrNull() ?: throw BydelHttpException("offline")
        BydelHttpResponse(status, emptyMap(), body)
    }

    private fun desk() = NewsletterDesk(url, "3.0.0-beta.2.1", storage, http, unfinished) { opened.add(it) }
    private fun say(status: Int, body: String) { answers.add(status to body) }
    private fun kept() = storage.snapshot().orEmpty() + wishes.snapshot().orEmpty()
    private fun state() = JSONObject(storage.snapshot()!!).getString("state")
    private fun paths() = asked.map { it.url.removePrefix(url) }

    /** Taps Subscribe with the app closed before anything was sent. */
    private fun closedWhileSubscribing() = unfinished.save(Unfinished.SignUp("you@example.com", "Sam"))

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
        assertEquals("later", state())
        desk().never()
        assertFalse(desk().update().mayAsk)
        assertEquals("never", state())
    }

    @Test
    fun aSignUpInterruptedByClosingIsSentAtTheNextStart() {
        closedWhileSubscribing()
        val desk = desk()
        assertEquals("shown as waiting before anything is sent", Stage.QUEUED, desk.update().stage)
        assertTrue(asked.isEmpty())
        say(200, """{"ok":true,"next":"check_email"}""")
        assertEquals(NewsUpdate(Stage.CONFIRM, false), desk.start())
        val body = JSONObject(asked.single().body!!)
        assertEquals("you@example.com Sam", body.getString("email") + " " + body.getString("name"))
        assertFalse(kept().contains("example.com") || kept().contains("Sam"))
        asked.clear()
        desk().start()
        assertFalse("sent once", paths().contains("/v1/subscribe"))
    }

    @Test
    fun anInterruptedSignUpThatWasAlreadyQueuedGoesOutOnce() {
        desk().subscribe("you@example.com", "Sam")
        closedWhileSubscribing()
        asked.clear()
        say(200, """{"ok":true,"next":"check_email"}""")
        val desk = desk()
        assertEquals(Stage.CONFIRM, desk.start().stage)
        desk.refresh(true)
        assertEquals(1, paths().count { it == "/v1/subscribe" })
        assertFalse(kept().contains("example.com"))
    }

    @Test
    fun anInterruptedSignUpWaitsWhenOfflineAndOpensNoBrowserByItself() {
        closedWhileSubscribing()
        assertEquals(Stage.QUEUED, desk().start().stage)
        assertNull("the client's own queue has it now", unfinished.get())
        assertEquals(Stage.QUEUED, desk().update().stage)
        closedWhileSubscribing()
        say(403, """{"ok":false,"error":"challenge_required","challenge_url":"$url/subscribe"}""")
        assertEquals(Stage.BROWSER, desk().start().stage)
        assertTrue(opened.isEmpty())
    }

    @Test
    fun theAddressIsForgottenOnceTheServerHasAnswered() {
        for (answer in listOf(200 to """{"ok":true,"next":"check_email"}""", 400 to """{"ok":false,"error":"disposable_email"}""")) {
            answers.add(answer)
            unfinished.save(Unfinished.SignUp("you@example.com", ""))
            desk().subscribe("you@example.com", "")
            assertNull(unfinished.get())
            assertFalse(kept().contains("example.com"))
        }
    }

    @Test
    fun aCancelSurvivesClosingAndNothingIsSentAfterIt() {
        desk().subscribe("you@example.com", "Sam")
        asked.clear()
        unfinished.save(Unfinished.Cancel)
        val desk = desk()
        assertEquals(Stage.OFF, desk.update().stage)
        desk.start()
        desk.refresh(false)
        assertTrue(paths().toString(), "/v1/subscribe" !in paths())
        assertFalse(kept().contains("example.com") || kept().contains("Sam"))
        assertNull(unfinished.get())
    }

    @Test
    fun aCancelStopsRequestsStillWaitingForTheirTurn() {
        val desk = desk()
        desk.subscribe("you@example.com", "")
        asked.clear()
        unfinished.save(Unfinished.Cancel)
        assertEquals(Stage.QUEUED, desk.refresh(true).stage)
        assertTrue(asked.isEmpty())
        assertEquals(Stage.OFF, desk.cancel().stage)
        // The same for a sign-up left from the last time.
        closedWhileSubscribing()
        val next = desk()
        unfinished.save(Unfinished.Cancel)
        next.start()
        assertTrue(asked.isEmpty())
        assertEquals(Stage.OFF, next.cancel().stage)
        assertFalse(kept().contains("example.com"))
    }

    @Test
    fun aCancelThatCameTooLateSaysSo() {
        val desk = desk()
        say(200, """{"ok":true,"next":"check_email"}""")
        desk.subscribe("you@example.com", "")
        unfinished.save(Unfinished.Cancel)
        assertEquals(Stage.CONFIRM, desk.cancel().stage)
        assertNull(unfinished.get())
        assertEquals("Sign-up cancelled.", NewsRules.cancelled(Stage.OFF))
        assertTrue(NewsRules.cancelled(Stage.CONFIRM).startsWith("It was already sent."))
    }

    @Test
    fun untilACancelHasAnsweredOtherAnswersChangeNothing() {
        val board = NewsBoard()
        board.take(NewsUpdate(Stage.QUEUED, false))
        board.cancel()
        assertFalse(board.take(NewsUpdate(Stage.OFF, true)))
        assertEquals(Stage.QUEUED, board.stage)
        assertTrue(board.cancelling && !board.mayAsk)
        assertTrue(board.take(NewsUpdate(Stage.OFF, false), ofCancel = true))
        assertEquals(Stage.OFF, board.stage)
        assertFalse(board.cancelling)
    }

    @Test
    fun oneMoreStepLinksThePageToThisPhoneAndCanBeCancelled() {
        val desk = desk()
        say(403, """{"ok":false,"error":"challenge_required","challenge_url":"$url/subscribe"}""")
        assertEquals(Stage.BROWSER, desk.subscribe("you@example.com", "").stage)
        val id = JSONObject(storage.snapshot()!!).getString("install_id")
        assertEquals("$url/subscribe?from=app&install_id=$id", desk.signUpPage())
        assertEquals(Stage.OFF, desk.cancel().stage)
        assertEquals(Stage.OFF, desk().update().stage)
        assertEquals("later", state())
        assertEquals("$url/subscribe?from=app&install_id=$id", desk().signUpPage())
    }

    @Test
    fun noRequestWhenNoOfferIsComing() {
        say(200, """{"ok":true,"project":{"public_signup":true}}""")
        val desk = desk()
        desk.refresh(false)
        desk.shown()
        desk.later()
        asked.clear()
        // A day later the client itself would ask again.
        storage.set(JSONObject(storage.get()!!).put("last_sync_at", "2020-01-01T00:00:00.000Z").toString())
        desk().refresh(false)
        assertTrue(asked.isEmpty())
    }

    @Test
    fun neverMeansNoRequestsAtAll() {
        desk().never()
        val desk = desk()
        desk.start()
        desk.refresh(false)
        assertTrue(asked.isEmpty())
    }

    @Test
    fun anUnsubscribeIsNoticedAtTheNextStart() {
        val desk = desk()
        say(200, """{"ok":true,"next":"done"}""")
        assertEquals(Stage.SUBSCRIBED, desk.subscribe("you@example.com", "").stage)
        say(200, """{"ok":true}""")
        say(200, """{"ok":true,"state":"unsubscribed"}""")
        assertEquals(Stage.OFF, desk().start().stage)
        asked.clear()
        desk().start()
        assertTrue("not signed up: nothing to look for", asked.isEmpty())
    }

    @Test
    fun looksForNewsOnlyWhenItHelps() {
        val minute = 60_000L
        for (stage in listOf(Stage.CONFIRM, Stage.BROWSER)) {
            assertFalse(NewsRules.due(stage, Moment.RUNNING, 60 * minute))
            assertTrue(NewsRules.due(stage, Moment.ARRIVED, minute) && NewsRules.due(stage, Moment.SETTINGS, minute))
            assertFalse(NewsRules.due(stage, Moment.SETTINGS, minute / 3))
        }
        assertFalse(NewsRules.due(Stage.QUEUED, Moment.RUNNING, 14 * minute) || NewsRules.due(Stage.QUEUED, Moment.SETTINGS, 14 * minute))
        assertTrue(NewsRules.due(Stage.QUEUED, Moment.RUNNING, 15 * minute) && NewsRules.due(Stage.QUEUED, Moment.ARRIVED, minute))
        assertTrue(NewsRules.due(Stage.SUBSCRIBED, Moment.ARRIVED, minute))
        assertFalse(NewsRules.due(Stage.SUBSCRIBED, Moment.SETTINGS, 60 * minute))
        assertFalse(NewsRules.due(Stage.OFF, Moment.ARRIVED, 60 * minute))
    }

    @Test
    fun saysWhatHappenedToASavedSignUp() {
        assertTrue(NewsRules.news(Stage.QUEUED, Stage.OFF)!!.second)
        assertTrue(NewsRules.news(Stage.QUEUED, Stage.BROWSER)!!.first.contains("browser"))
        assertFalse(NewsRules.news(Stage.CONFIRM, Stage.SUBSCRIBED)!!.second)
        assertNull(NewsRules.news(Stage.OFF, Stage.SUBSCRIBED))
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

    @Test
    fun signupTokenIsStoredReusedAndSentOnUnsubscribe() {
        val desk = desk()
        say(200, """{"ok":true,"next":"check_email","signup_token":"tok-1"}""")
        assertEquals(Stage.CONFIRM, desk.subscribe("you@example.com", "").stage)
        assertEquals("tok-1", JSONObject(storage.snapshot()!!).getString("signup_token"))
        assertFalse(kept().contains("example.com"))

        // Second sign-up sends the stored signup_token and saves the new one.
        say(200, """{"ok":true,"next":"check_email","signup_token":"tok-2"}""")
        assertEquals(Stage.CONFIRM, desk.subscribe("you@example.com", "").stage)
        assertEquals("tok-1", JSONObject(asked[1].body!!).getString("signup_token"))
        assertEquals("tok-2", JSONObject(storage.snapshot()!!).getString("signup_token"))

        // Cancel calls POST /v1/unsubscribe with the latest token and clears it.
        say(200, """{"ok":true}""")
        val ended = desk.cancel()
        assertEquals(Stage.OFF, ended.stage)
        assertFalse(ended.cancelQueued)
        val unsub = asked.last()
        assertEquals(com.bydel.client.HttpMethod.POST, unsub.method)
        assertEquals("$url/v1/unsubscribe", unsub.url)
        assertEquals("tok-2", JSONObject(unsub.body!!).getString("signup_token"))
        assertTrue(JSONObject(storage.snapshot()!!).isNull("signup_token"))
        assertNull(unfinished.get())
    }

    @Test
    fun offlineAndRetryableUnsubscribeKeepIntentUntilAccepted() {
        val desk = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-retry"}""")
        assertEquals(Stage.SUBSCRIBED, desk.subscribe("you@example.com", "").stage)

        // Offline: keep Unfinished.Cancel and signup_token.
        unfinished.save(Unfinished.Cancel)
        val offline = desk.cancel()
        assertEquals(Stage.SUBSCRIBED, offline.stage)
        assertTrue(offline.cancelQueued)
        assertEquals(Unfinished.Cancel, unfinished.get())
        assertEquals("tok-retry", JSONObject(storage.snapshot()!!).getString("signup_token"))
        assertTrue(NewsRules.cancelled(offline.stage, offline.cancelQueued).contains("unsubscribe you"))

        // 500 on refresh retry: still kept.
        say(500, """{"ok":false,"error":"server_error"}""")
        val retry500 = desk.refresh(false)
        assertTrue(retry500.cancelQueued)
        assertEquals(Unfinished.Cancel, unfinished.get())

        // 429 on restart: still kept.
        say(429, """{"ok":false,"error":"rate_limited"}""")
        val retry429 = desk().start()
        assertTrue(retry429.cancelQueued)
        assertEquals(Unfinished.Cancel, unfinished.get())

        // Server back: 200 clears token and intent.
        say(200, """{"ok":true}""")
        val done = desk().refresh(false)
        assertEquals(Stage.OFF, done.stage)
        assertFalse(done.cancelQueued)
        assertNull(unfinished.get())
        assertTrue(JSONObject(storage.snapshot()!!).isNull("signup_token"))
    }

    @Test
    fun invalidTokenOnUnsubscribeClearsTokenAndFinishesCancel() {
        val desk = desk()
        say(200, """{"ok":true,"next":"check_email","signup_token":"tok-old"}""")
        assertEquals(Stage.CONFIRM, desk.subscribe("you@example.com", "").stage)
        unfinished.save(Unfinished.Cancel)
        say(400, """{"ok":false,"error":"invalid_token"}""")
        val done = desk.cancel()
        assertEquals(Stage.OFF, done.stage)
        assertFalse(done.cancelQueued)
        assertNull(unfinished.get())
        assertTrue(JSONObject(storage.snapshot()!!).isNull("signup_token"))
    }

    @Test
    fun olderBuildStateWithoutSignupTokenStillWorks() {
        storage.set("""{"schema_version":1,"install_id":"11111111-1111-4111-8111-111111111111","state":"subscribed"}""")
        val desk = desk()
        assertEquals(Stage.SUBSCRIBED, desk.update().stage)
        val ended = desk.cancel()
        assertEquals(Stage.SUBSCRIBED, ended.stage)
        assertFalse(ended.cancelQueued)
        assertTrue(asked.isEmpty())
        assertNull(unfinished.get())
    }

    @Test
    fun offerWaitsWhileUpdateNoticeIsShowingThenAppearsOnceDismissed() {
        val manifest = """{"schema":1,"channels":{"stable":{"version":"9.9.0","notes_url":"https://intermux.me/releases","platforms":{"android":{}}}}}"""
        val withNotice = UpdateState(checkOnOpen = true, manifest = manifest)
        val update = withNotice.found("3.0.0-beta.2.1", 30)!!
        assertTrue(withNotice.announces(update))

        say(200, """{"ok":true,"project":{"public_signup":true}}""")
        val desk = desk()
        assertTrue(desk.refresh(false).mayAsk)

        // While the update notice is showing, the routes screen is not quiet: no offer, no showing counted.
        var askedRelease: String? = null
        val canOffer = { notices: UpdateState ->
            val showing = notices.found("3.0.0-beta.2.1", 30)?.let { notices.announces(it) } == true
            NewsRules.quiet(onRoutes = true, busy = false, updateNotice = showing) &&
                NewsRules.ready(NewsRules.FIRST_OPEN, routed = true, stage = Stage.OFF, asked = askedRelease, version = "3.0.0-beta.2.1")
        }
        assertFalse(canOffer(withNotice))
        assertEquals(0, JSONObject(storage.snapshot()!!).optInt("ask_count"))

        // Dismissed by skipping the version or turning off update checks: the offer appears and counts as its first showing.
        for (dismissed in listOf(withNotice.copy(skipped = update.key), withNotice.copy(checkOnOpen = false))) {
            assertTrue(canOffer(dismissed))
        }
        assertTrue(desk.update().mayAsk)
        askedRelease = NewsRules.release("3.0.0-beta.2.1")
        desk.shown()
        assertEquals(1, JSONObject(storage.snapshot()!!).getInt("ask_count"))
    }
}
