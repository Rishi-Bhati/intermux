package io.github.rishibhati.intermux.news

import com.bydel.client.BydelHttpClient
import com.bydel.client.BydelHttpException
import com.bydel.client.BydelHttpRequest
import com.bydel.client.BydelHttpResponse
import com.bydel.client.MemoryStorage
import com.bydel.client.ProjectConfig
import com.bydel.client.PromptPolicy
import com.bydel.client.PromptState
import io.github.rishibhati.intermux.ui.NewsletterView
import io.github.rishibhati.intermux.ui.SettingsView
import io.github.rishibhati.intermux.update.UpdateState
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

import java.time.Instant

class NewsletterDeskTest {
    private val url = Newsletter.PROJECT_URL
    private val storage = MemoryStorage()
    private val meta = MemoryStorage()
    private val wishes = MemoryStorage()
    private val unfinished = UnfinishedStore(wishes)
    private var nowSecs = 1_700_000_000L
    private val answers = ArrayDeque<Triple<Int, Map<String, String>, String>>()
    private val asked = ArrayList<BydelHttpRequest>()
    private val opened = ArrayList<String>()
    private val http = BydelHttpClient { request ->
        asked.add(request)
        val (status, headers, body) = answers.removeFirstOrNull() ?: throw BydelHttpException("offline")
        BydelHttpResponse(status, headers, body)
    }

    private fun desk(version: String = "3.0.0-beta.2.1") =
        NewsletterDesk(url, version, storage, http, unfinished, { opened.add(it) }, meta) { nowSecs }
    private fun say(status: Int, body: String, headers: Map<String, String> = emptyMap()) {
        answers.add(Triple(status, headers, body))
    }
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
    fun prereleaseVersionsUseBetaChannel() {
        assertEquals(com.bydel.client.BuildChannel.BETA, NewsletterDesk.buildChannel("3.0.0-beta.2.1"))
        assertEquals(com.bydel.client.BuildChannel.BETA, NewsletterDesk.buildChannel("3.0.0-rc.1"))
        assertEquals(com.bydel.client.BuildChannel.BETA, NewsletterDesk.buildChannel("3.0.0-alpha.1"))
        assertEquals(com.bydel.client.BuildChannel.STABLE, NewsletterDesk.buildChannel("3.0.0"))
        assertEquals(com.bydel.client.BuildChannel.STABLE, NewsletterDesk.buildChannel("3.0.0+a4"))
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
            say(answer.first, answer.second)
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
        assertEquals("You're unsubscribed.", NewsRules.cancelled(Stage.OFF, wasSubscribed = true))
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
        // A finished step's line gives way to the new state; other lines stay.
        for (step in listOf(Stage.CONFIRM, Stage.BROWSER, Stage.QUEUED)) {
            assertTrue(NewsRules.aboutStep(NewsRules.accepted(step, "you@example.com")))
        }
        assertFalse(NewsRules.aboutStep(NewsRules.accepted(Stage.SUBSCRIBED, "you@example.com")))
        assertFalse(NewsRules.aboutStep("Firefox moved to Wi-Fi."))
        assertFalse(NewsRules.aboutStep(null))
    }

    @Test
    fun asksOnlyWhenUsefulAndNotSubscribed() {
        assertTrue(NewsRules.ready(3, true, Stage.OFF))
        assertTrue(NewsRules.ready(9, true, Stage.OFF))
        assertFalse(NewsRules.ready(2, true, Stage.OFF))
        assertFalse(NewsRules.ready(3, false, Stage.OFF))
        assertFalse(NewsRules.ready(3, true, Stage.CONFIRM))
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

        // Offline: keep pending unsubscribe, Unfinished.Cancel, and signup_token.
        unfinished.save(Unfinished.Cancel)
        val offline = desk.cancel()
        assertEquals(Stage.SUBSCRIBED, offline.stage)
        assertTrue(offline.cancelQueued)
        assertTrue(offline.unsubscribing)
        assertEquals(Unfinished.Cancel, unfinished.get())
        assertEquals("tok-retry", JSONObject(storage.snapshot()!!).getString("signup_token"))
        assertTrue(NewsRules.cancelled(offline.stage, offline.cancelQueued).contains("unsubscribe you"))

        // Before backoff elapses, background refresh does not hammer the server.
        assertEquals(2, asked.size)
        desk.refresh(false)
        assertEquals(2, asked.size)

        // Advance past initial backoff: 500 keeps pending unsubscribe.
        nowSecs += 120
        say(500, """{"ok":false,"error":"server_error"}""")
        val retry500 = desk.refresh(false)
        assertTrue(retry500.cancelQueued)
        assertTrue(retry500.unsubscribing)

        // Retry-After on 429 across restart is honoured.
        say(429, """{"ok":false,"error":"rate_limited"}""", mapOf("Retry-After" to "300"))
        val restarted = desk()
        assertTrue(restarted.update().unsubscribing)
        val retry429 = restarted.cancel()
        assertTrue(retry429.cancelQueued)
        assertEquals(nowSecs + 300, JSONObject(meta.snapshot()!!).getJSONObject("pending_unsubscribe").getLong("next_at"))

        // 503 project_paused counts as "later".
        nowSecs += 300
        say(503, """{"ok":false,"error":"project_paused"}""")
        val retry503 = restarted.refresh(false)
        assertTrue(retry503.cancelQueued)
        assertTrue(retry503.unsubscribing)

        // Server back: 200 {"ok":true} clears token, pending unsubscribe, and intent.
        nowSecs += NewsletterDesk.UNSUB_MAX_DELAY_SECS
        say(200, """{"ok":true}""")
        val done = desk().refresh(false)
        assertEquals(Stage.OFF, done.stage)
        assertFalse(done.cancelQueued)
        assertFalse(done.unsubscribing)
        assertNull(unfinished.get())
        assertTrue(JSONObject(storage.snapshot()!!).isNull("signup_token"))
    }

    @Test
    fun unsubscribeOnlySucceedsOn200JsonOkTrue() {
        for ((status, body) in listOf(
            200 to "<html>captive portal</html>",
            200 to """{"ok":false,"error":"nope"}""",
            200 to """{"next":"done"}""",
            204 to "",
            302 to "",
        )) {
            storage.set("")
            meta.set("")
            wishes.set("")
            asked.clear()
            answers.clear()
            val d = desk()
            say(200, """{"ok":true,"next":"done","signup_token":"tok-f1"}""")
            assertEquals(Stage.SUBSCRIBED, d.subscribe("you@example.com", "").stage)
            say(status, body)
            val res = d.cancel()
            assertEquals("status=$status body=$body", Stage.SUBSCRIBED, res.stage)
            assertTrue("status=$status body=$body", res.cancelQueued)
            assertTrue("status=$status body=$body", res.unsubscribing)
            assertEquals("tok-f1", JSONObject(storage.snapshot()!!).getString("signup_token"))
        }
    }

    @Test
    fun unsubscribeInvalidTokenKeepsStateAndReportsCannotCancel() {
        val desk = desk()
        say(200, """{"ok":true,"next":"check_email","signup_token":"tok-old"}""")
        assertEquals(Stage.CONFIRM, desk.subscribe("you@example.com", "").stage)
        unfinished.save(Unfinished.Cancel)
        say(400, """{"ok":false,"error":"invalid_token"}""")
        val done = desk.cancel()
        assertEquals(Stage.CONFIRM, done.stage)
        assertFalse(done.cancelQueued)
        assertTrue(done.cannotCancel)
        assertFalse(done.hasToken)
        assertFalse(done.unsubscribing)
        assertNull(unfinished.get())
        assertTrue(JSONObject(storage.snapshot()!!).isNull("signup_token"))
        assertTrue(NewsRules.cancelled(done.stage, done.cancelQueued, done.cannotCancel).contains("unsubscribe link"))
    }

    @Test
    fun cancellingNewerAttemptNeverSendsEarlierToken() {
        // Case 1: browser check for B while A is in CONFIRM with tok-a.
        val d1 = desk()
        say(200, """{"ok":true,"next":"check_email","signup_token":"tok-a"}""")
        assertEquals(Stage.CONFIRM, d1.subscribe("a@example.com", "").stage)
        say(403, """{"ok":false,"error":"challenge_required","challenge_url":"$url/subscribe"}""")
        assertEquals(Stage.BROWSER, d1.subscribe("b@example.com", "").stage)
        val c1 = d1.cancel()
        assertEquals(Stage.CONFIRM, c1.stage)
        assertFalse(paths().any { it == "/v1/unsubscribe" })
        assertEquals("tok-a", JSONObject(storage.snapshot()!!).getString("signup_token"))

        // Case 2: B queued offline while A is SUBSCRIBED with tok-a.
        storage.set("")
        meta.set("")
        wishes.set("")
        asked.clear()
        answers.clear()
        val d2 = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-a"}""")
        assertEquals(Stage.SUBSCRIBED, d2.subscribe("a@example.com", "").stage)
        assertEquals(Stage.QUEUED, d2.subscribe("b@example.com", "").stage)
        val c2 = d2.cancel()
        assertEquals(Stage.SUBSCRIBED, c2.stage)
        assertFalse(paths().any { it == "/v1/unsubscribe" })
        assertEquals("tok-a", JSONObject(storage.snapshot()!!).getString("signup_token"))
    }

    @Test
    fun resubscribingWhileUnsubscribeWaitsHandlesSameAndDifferentAddresses() {
        // Same address & same sign-up drops waiting cancel.
        val d1 = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-same"}""")
        assertEquals(Stage.SUBSCRIBED, d1.subscribe("you@example.com", "").stage)
        assertTrue(d1.cancel().unsubscribing)
        say(200, """{"ok":true,"next":"done","signup_token":"tok-same"}""")
        val same = d1.subscribe("you@example.com", "")
        assertEquals(Stage.SUBSCRIBED, same.stage)
        assertFalse(same.unsubscribing)
        assertEquals("tok-same", JSONObject(asked.last().body!!).getString("signup_token"))

        // Different address: old cancel runs first; if still offline, old token is not sent with B,
        // and finishing A later does not wipe B.
        storage.set("")
        meta.set("")
        wishes.set("")
        asked.clear()
        answers.clear()
        val d2 = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-old-a"}""")
        assertEquals(Stage.SUBSCRIBED, d2.subscribe("a@example.com", "").stage)
        assertTrue(d2.cancel().unsubscribing)
        say(503, """{"ok":false,"error":"project_paused"}""")
        say(200, """{"ok":true,"next":"check_email","signup_token":"tok-new-b"}""")
        val b = d2.subscribe("b@example.com", "")
        assertEquals(Stage.CONFIRM, b.stage)
        assertFalse(b.unsubscribing)
        assertTrue(b.hasToken)
        assertFalse(JSONObject(meta.snapshot()!!).isNull("pending_unsubscribe"))
        assertTrue(asked[2].url.endsWith("/v1/unsubscribe"))
        assertTrue(asked[3].url.endsWith("/v1/subscribe"))
        assertFalse(JSONObject(asked[3].body!!).has("signup_token"))

        nowSecs += NewsletterDesk.UNSUB_MAX_DELAY_SECS
        say(200, """{"ok":true}""")
        val after = d2.refresh(false)
        assertEquals(Stage.CONFIRM, after.stage)
        assertFalse(after.unsubscribing)
        assertEquals("tok-new-b", JSONObject(storage.snapshot()!!).getString("signup_token"))
    }

    @Test
    fun r1ExpiredCancelStillTriesOnceBeforeGivingUp() {
        val d = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-old-ok"}""")
        assertEquals(Stage.SUBSCRIBED, d.subscribe("you@example.com", "").stage)
        assertTrue(d.cancel().unsubscribing)
        nowSecs += NewsletterDesk.UNSUB_MAX_AGE_SECS + 86_400L
        say(200, """{"ok":true}""")
        val res = d.refresh(false)
        assertEquals(Stage.OFF, res.stage)
        assertFalse(res.cannotCancel)
        assertFalse(res.unsubscribing)
    }

    @Test
    fun r3CancelWithPendingAAndActiveBCancelsBothAndShowsBActions() {
        val d = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-a"}""")
        assertEquals(Stage.SUBSCRIBED, d.subscribe("a@example.com", "").stage)
        assertTrue(d.cancel().unsubscribing)
        say(503, """{"ok":false,"error":"project_paused"}""")
        say(200, """{"ok":true,"next":"done","signup_token":"tok-b"}""")
        val b = d.subscribe("b@example.com", "")
        assertEquals(Stage.SUBSCRIBED, b.stage)
        assertFalse(b.unsubscribing)
        assertTrue(b.hasToken)

        unfinished.save(Unfinished.Cancel)
        say(503, """{"ok":false,"error":"project_paused"}""")
        val c1 = d.cancel()
        assertTrue(c1.cancelQueued)
        assertEquals(Unfinished.Cancel, unfinished.get())

        nowSecs += NewsletterDesk.UNSUB_MAX_DELAY_SECS
        say(200, """{"ok":true}""")
        say(200, """{"ok":true}""")
        val c2 = d.refresh(false)
        assertEquals(Stage.OFF, c2.stage)
        assertFalse(c2.unsubscribing)
        assertNull(unfinished.get())
        val unsubs = asked.filter { it.url.endsWith("/v1/unsubscribe") }
            .map { JSONObject(it.body!!).getString("signup_token") }
        assertEquals(listOf("tok-a", "tok-a", "tok-a", "tok-a", "tok-b"), unsubs)
    }

    @Test
    fun r4CancelAOfflineQueueBCancelBEndsOffWhenAConfirms() {
        val d = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-a"}""")
        assertEquals(Stage.SUBSCRIBED, d.subscribe("a@example.com", "").stage)
        assertTrue(d.cancel().unsubscribing)
        assertEquals(Stage.QUEUED, d.subscribe("b@example.com", "").stage)
        val cb = d.cancel()
        assertEquals(Stage.OFF, cb.stage)
        assertTrue(cb.cancelQueued)
        nowSecs += NewsletterDesk.UNSUB_MAX_DELAY_SECS
        say(200, """{"ok":true}""")
        val done = d.refresh(false)
        assertEquals(Stage.OFF, done.stage)
        assertFalse(done.unsubscribing)
    }

    @Test
    fun r5StartWithWaitingCancelAndInterruptedSignupSendsSignup() {
        val d = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-a"}""")
        assertEquals(Stage.SUBSCRIBED, d.subscribe("a@example.com", "").stage)
        assertTrue(d.cancel().unsubscribing)
        // User pressed Subscribe B and app closed before it went out.
        unfinished.save(Unfinished.SignUp("b@example.com", ""))
        say(503, """{"ok":false,"error":"project_paused"}""")
        say(200, """{"ok":true,"next":"check_email","signup_token":"tok-b"}""")
        val res = desk().start()
        assertEquals(Stage.CONFIRM, res.stage)
        assertNull(unfinished.get())
        assertEquals("tok-b", JSONObject(storage.snapshot()!!).getString("signup_token"))
    }

    @Test
    fun r2BackgroundCannotCancelFromStartAndRefresh() {
        // From start()
        val d1 = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-s"}""")
        assertEquals(Stage.SUBSCRIBED, d1.subscribe("a@example.com", "").stage)
        assertTrue(d1.cancel().unsubscribing)
        nowSecs += NewsletterDesk.UNSUB_MAX_DELAY_SECS
        say(400, """{"ok":false,"error":"invalid_token"}""")
        val fromStart = desk().start()
        assertTrue(fromStart.cannotCancel)
        assertFalse(fromStart.unsubscribing)
        assertEquals(Stage.SUBSCRIBED, fromStart.stage)

        // From refresh()
        storage.set("")
        meta.set("")
        wishes.set("")
        asked.clear()
        answers.clear()
        val d2 = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-r"}""")
        assertEquals(Stage.SUBSCRIBED, d2.subscribe("a@example.com", "").stage)
        assertTrue(d2.cancel().unsubscribing)
        nowSecs += NewsletterDesk.UNSUB_MAX_DELAY_SECS
        say(400, """{"ok":false,"error":"invalid_token"}""")
        val fromRefresh = d2.refresh(false)
        assertTrue(fromRefresh.cannotCancel)
        assertFalse(fromRefresh.unsubscribing)
        assertEquals(Stage.SUBSCRIBED, fromRefresh.stage)
    }

    @Test
    fun unsubscribeStopsAfter30DaysWithCannotCancel() {
        val d = desk()
        say(200, """{"ok":true,"next":"done","signup_token":"tok-30d"}""")
        assertEquals(Stage.SUBSCRIBED, d.subscribe("you@example.com", "").stage)
        assertTrue(d.cancel().unsubscribing)
        nowSecs += NewsletterDesk.UNSUB_MAX_AGE_SECS
        val expired = d.refresh(false)
        assertEquals(Stage.SUBSCRIBED, expired.stage)
        assertTrue(expired.cannotCancel)
        assertFalse(expired.hasToken)
        assertFalse(expired.unsubscribing)
        assertTrue(JSONObject(storage.snapshot()!!).isNull("signup_token"))
    }

    @Test
    fun firstSignupBehindCaptivePortalIsQueued() {
        for ((status, body) in listOf(
            200 to "<html>Login</html>",
            200 to """{"ok":true}""",
            403 to "<html>Blocked</html>",
            204 to "",
            302 to "",
        )) {
            storage.set("")
            meta.set("")
            wishes.set("")
            asked.clear()
            answers.clear()
            say(status, body)
            val res = desk().subscribe("you@example.com", "")
            assertEquals("status=$status body=$body", Stage.QUEUED, res.stage)
            assertNull("status=$status body=$body", res.error)
        }
    }

    @Test
    fun clockJumpBackwardsDoesNotStallQueues() {
        val future = Instant.ofEpochSecond(nowSecs + 10 * 86_400L).toString()
        storage.set(
            """{"schema_version":1,"install_id":"11111111-1111-4111-8111-111111111111","state":"subscribed","signup_token":"tok-clk","last_sync_at":"$future","queue":[{"id":"1","kind":"subscribe","next_retry_at":"$future","attempts":1,"payload":{}}]}""",
        )
        meta.set(
            """{"pending_unsubscribe":{"token":"tok-clk","first_at":${nowSecs + 5 * 86_400L},"next_at":${nowSecs + 10 * 86_400L},"attempts":2}}""",
        )
        val d = desk()
        val healed = JSONObject(meta.snapshot()!!).getJSONObject("pending_unsubscribe")
        assertTrue(healed.getLong("first_at") <= nowSecs && healed.getLong("next_at") <= nowSecs)
        val saved = JSONObject(storage.snapshot()!!)
        assertTrue(Instant.parse(saved.getString("last_sync_at")).epochSecond <= nowSecs)
        assertTrue(Instant.parse(saved.getJSONArray("queue").getJSONObject(0).getString("next_retry_at")).epochSecond <= nowSecs)
        say(200, """{"ok":true}""")
        d.refresh(false)
        assertTrue(JSONObject(meta.snapshot()!!).isNull("pending_unsubscribe"))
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
        val canOffer = { notices: UpdateState ->
            val showing = notices.found("3.0.0-beta.2.1", 30)?.let { notices.announces(it) } == true
            NewsRules.quiet(onRoutes = true, busy = false, updateNotice = showing) &&
                NewsRules.ready(NewsRules.FIRST_OPEN, routed = true, stage = Stage.OFF)
        }
        assertFalse(canOffer(withNotice))
        assertEquals(0, JSONObject(storage.snapshot()!!).optInt("ask_count"))

        // Dismissed by skipping the version or turning off update checks: the offer appears and counts as its first showing.
        for (dismissed in listOf(withNotice.copy(skipped = update.key), withNotice.copy(checkOnOpen = false))) {
            assertTrue(canOffer(dismissed))
        }
        assertTrue(desk.update().mayAsk)
        desk.shown()
        assertEquals(1, JSONObject(storage.snapshot()!!).getInt("ask_count"))
    }

    @Test
    fun settingsPlacesNewsletterRightAfterAppearanceWithoutMovingCoreSections() {
        val phone = SettingsView.sectionOrder(wide = false)
        assertEquals(listOf("vpn_control", "saved_routes", "recently_removed", "networks"), phone.take(4))
        assertEquals(phone.indexOf("appearance") + 1, phone.indexOf("newsletter"))
        assertTrue(phone.indexOf("newsletter") < phone.indexOf("recovery"))
        assertTrue(phone.indexOf("newsletter") < phone.indexOf("updates"))

        val tablet = SettingsView.sectionOrder(wide = true)
        assertEquals(tablet.indexOf("appearance") + 1, tablet.indexOf("newsletter"))
        assertTrue(tablet.indexOf("newsletter") < tablet.indexOf("diagnostics"))
        assertEquals(tablet.size, phone.size)
        assertEquals(tablet.toSet(), phone.toSet())
        assertEquals("Manage routes, the newsletter, updates, and diagnostics.", SettingsView.SUBTITLE)
    }

    @Test
    fun newsletterWordsMatchDesktopForEveryState() {
        assertEquals("Off", NewsletterView.words(Stage.OFF).first)
        assertEquals("Waiting", NewsletterView.words(Stage.QUEUED).first)
        assertEquals("One more step", NewsletterView.words(Stage.BROWSER).first)
        assertEquals("Confirm by email", NewsletterView.words(Stage.CONFIRM).first)
        assertEquals("Unsubscribing", NewsletterView.words(Stage.SUBSCRIBED, unsubscribing = true).first)

        val withToken = NewsletterView.words(Stage.SUBSCRIBED, unsubscribing = false, hasToken = true)
        assertEquals("On", withToken.first)
        assertEquals("You get InterMux news by email. You can unsubscribe here any time.", withToken.third)

        val withoutToken = NewsletterView.words(Stage.SUBSCRIBED, unsubscribing = false, hasToken = false)
        assertEquals("On", withoutToken.first)
        assertEquals("To change what you get or to unsubscribe, use the link in any of our emails.", withoutToken.third)
    }

    private fun resetTestState(t0: Long = 1_700_000_000L) {
        storage.set("")
        meta.set("")
        wishes.set("")
        asked.clear()
        answers.clear()
        opened.clear()
        nowSecs = t0
    }

    @Test
    fun askFlow1LaterRemindsOnceAfterThreeDaysThenNever() {
        val t0 = 1_700_000_000L
        resetTestState(t0)
        val openJson = """{"ok":true,"project":{"public_signup":true},"prompt_policy":{"first_ask_after_days":0,"reask_after_days":30,"max_asks":2}}"""

        val d1 = desk("3.0.0")
        say(200, openJson)
        assertTrue(d1.refresh(false).mayAsk)
        d1.shown()
        assertFalse(d1.later().mayAsk)

        // Clock set backwards must neither crash nor show early.
        nowSecs = t0 - 10 * 86_400L
        asked.clear()
        val back = desk("3.0.0")
        assertFalse(back.update().mayAsk)
        assertFalse(back.refresh(false).mayAsk)
        assertTrue(asked.isEmpty())

        // 2 days 23 hours later: no card and no request.
        nowSecs = t0 + 2 * 86_400L + 23 * 3600L
        asked.clear()
        val early = desk("3.0.0")
        assertFalse(early.update().mayAsk)
        assertFalse(early.refresh(false).mayAsk)
        assertTrue(asked.isEmpty())

        // 3 days later: reminder card appears (even though server policy says 30 days).
        nowSecs = t0 + NewsletterDesk.REMIND_AFTER
        val due = desk("3.0.0")
        assertTrue(due.update().mayAsk)
        due.shown()
        assertFalse(due.later().mayAsk)

        // 1 year later, on both 3.0.0 and a new version 3.1.0: never again, no request.
        nowSecs = t0 + 365 * 86_400L
        for (v in listOf("3.0.0", "3.1.0")) {
            asked.clear()
            val after = desk(v)
            assertFalse(v, after.update().mayAsk)
            assertFalse(v, after.refresh(false).mayAsk)
            assertTrue(v, asked.isEmpty())
        }
    }

    @Test
    fun askFlow2CardLeftOpenOnCloseCountsAsLaterThenNever() {
        val t0 = 1_700_000_000L
        resetTestState(t0)
        val openJson = """{"ok":true,"project":{"public_signup":true}}"""

        // First card shown, app closed without answering.
        val d1 = desk("3.0.0")
        say(200, openJson)
        assertTrue(d1.refresh(false).mayAsk)
        d1.shown()

        // Restart counts it as Maybe later; 2d 23h later: no card, no request.
        val restarted = desk("3.0.0")
        assertEquals("later", state())
        assertFalse(restarted.update().mayAsk)
        nowSecs = t0 + 2 * 86_400L + 23 * 3600L
        asked.clear()
        val early = desk("3.0.0")
        assertFalse(early.refresh(false).mayAsk)
        assertTrue(asked.isEmpty())

        // 3 days later: second card shown, app closed without answering.
        nowSecs = t0 + NewsletterDesk.REMIND_AFTER
        val second = desk("3.0.0")
        assertTrue(second.update().mayAsk)
        second.shown()

        // Never again after second card left open (check at +3d and +1y).
        for (advance in listOf(NewsletterDesk.REMIND_AFTER, 365 * 86_400L)) {
            nowSecs = t0 + NewsletterDesk.REMIND_AFTER + advance
            asked.clear()
            val after = desk("3.0.0")
            assertFalse(after.update().mayAsk)
            assertFalse(after.refresh(false).mayAsk)
            assertTrue(asked.isEmpty())
        }
    }

    @Test
    fun askFlow3DontAskAgainAtFirstAndSecondCardIsFinal() {
        val t0 = 1_700_000_000L
        val openJson = """{"ok":true,"project":{"public_signup":true}}"""

        // First card -> Don't ask again.
        resetTestState(t0)
        val d1 = desk("3.0.0")
        say(200, openJson)
        assertTrue(d1.refresh(false).mayAsk)
        d1.shown()
        assertFalse(d1.never().mayAsk)
        nowSecs = t0 + 365 * 86_400L
        asked.clear()
        val after1 = desk("3.1.0")
        assertFalse(after1.update().mayAsk)
        assertFalse(after1.refresh(false).mayAsk)
        assertTrue(asked.isEmpty())

        // Second card -> Don't ask again.
        resetTestState(t0)
        val d2 = desk("3.0.0")
        say(200, openJson)
        assertTrue(d2.refresh(false).mayAsk)
        d2.shown()
        d2.later()
        nowSecs = t0 + NewsletterDesk.REMIND_AFTER
        val second = desk("3.0.0")
        assertTrue(second.update().mayAsk)
        second.shown()
        assertFalse(second.never().mayAsk)
        nowSecs = t0 + 365 * 86_400L
        asked.clear()
        val after2 = desk("3.1.0")
        assertFalse(after2.update().mayAsk)
        assertFalse(after2.refresh(false).mayAsk)
        assertTrue(asked.isEmpty())
    }

    @Test
    fun askFlow4SubscribeFromCardOrSettingsNeverAsksAgain() {
        val t0 = 1_700_000_000L
        val openJson = """{"ok":true,"project":{"public_signup":true}}"""

        for (fromCard in listOf(true, false)) {
            for (ending in listOf("confirmed", "cancelled", "unsubscribed", "expired", "later_refused")) {
                resetTestState(t0)
                val d = desk("3.0.0")
                if (fromCard) {
                    say(200, openJson)
                    assertTrue(d.refresh(false).mayAsk)
                    d.shown()
                }
                when (ending) {
                    "confirmed" -> {
                        say(200, """{"ok":true,"next":"done","signup_token":"t1"}""")
                        assertEquals(Stage.SUBSCRIBED, d.subscribe("you@example.com", "").stage)
                    }
                    "cancelled" -> {
                        say(200, """{"ok":true,"next":"check_email","signup_token":"t2"}""")
                        assertEquals(Stage.CONFIRM, d.subscribe("you@example.com", "").stage)
                        say(200, """{"ok":true}""")
                        assertEquals(Stage.OFF, d.cancel().stage)
                    }
                    "unsubscribed" -> {
                        say(200, """{"ok":true,"next":"done","signup_token":"t3"}""")
                        assertEquals(Stage.SUBSCRIBED, d.subscribe("you@example.com", "").stage)
                        say(200, """{"ok":true}""")
                        assertEquals(Stage.OFF, d.cancel().stage)
                    }
                    "expired" -> {
                        say(200, """{"ok":true,"next":"check_email","signup_token":"t4"}""")
                        assertEquals(Stage.CONFIRM, d.subscribe("you@example.com", "").stage)
                        say(200, openJson)
                        say(200, """{"ok":true,"state":"not_asked"}""")
                        assertEquals(Stage.OFF, d.refresh(true).stage)
                    }
                    "later_refused" -> {
                        assertEquals(Stage.QUEUED, d.subscribe("you@example.com", "").stage)
                        say(400, """{"ok":false,"error":"disposable_email"}""")
                        say(200, openJson)
                        assertEquals(Stage.OFF, d.refresh(true).stage)
                    }
                }

                nowSecs = t0 + 365 * 86_400L
                asked.clear()
                val after = desk("3.1.0")
                assertFalse("fromCard=$fromCard ending=$ending", after.update().mayAsk)
                if (ending != "confirmed") {
                    assertFalse("fromCard=$fromCard ending=$ending", after.refresh(false).mayAsk)
                    assertTrue("fromCard=$fromCard ending=$ending: ${paths()}", asked.isEmpty())
                }
            }
        }

        // Immediate refusal in the open form does NOT count as signed_up_once.
        resetTestState(t0)
        val d = desk("3.0.0")
        say(200, openJson)
        assertTrue(d.refresh(false).mayAsk)
        say(400, """{"ok":false,"error":"invalid_email"}""")
        val refused = d.subscribe("you@example.com", "")
        assertTrue(refused.error != null)
        assertFalse(JSONObject(meta.snapshot() ?: "{}").optBoolean("signed_up_once", false))
        assertTrue(refused.mayAsk)
    }

    @Test
    fun askFlow5SignupClosedAtReminderWaitsUntilOpen() {
        val t0 = 1_700_000_000L
        resetTestState(t0)
        val openJson = """{"ok":true,"project":{"public_signup":true}}"""
        val closedJson = """{"ok":true,"project":{"public_signup":false}}"""

        val d = desk("3.0.0")
        say(200, openJson)
        assertTrue(d.refresh(false).mayAsk)
        d.shown()
        d.later()

        // At 3 days, sign-up is closed: no card.
        nowSecs = t0 + NewsletterDesk.REMIND_AFTER
        asked.clear()
        val at3d = desk("3.0.0")
        say(200, closedJson)
        assertFalse(at3d.refresh(false).mayAsk)
        assertEquals(listOf("/v1/config"), paths())

        // Next day, sign-up opens again: reminder card comes.
        nowSecs = t0 + NewsletterDesk.REMIND_AFTER + 86_400L
        asked.clear()
        val at4d = desk("3.0.0")
        say(200, openJson)
        assertTrue(at4d.refresh(false).mayAsk)
        assertEquals(listOf("/v1/config"), paths())

        // Server max_asks == 0 and first_ask_after_days are still respected.
        val zeroMax = ProjectConfig(promptPolicy = PromptPolicy(maxAsks = 0L))
        assertFalse(NewsletterDesk.mayOffer(PromptState.NOT_ASKED, 0, t0, null, false, zeroMax, t0))
        val waitSeven = ProjectConfig(promptPolicy = PromptPolicy(firstAskAfterDays = 7L, maxAsks = 2L))
        assertFalse(NewsletterDesk.mayOffer(PromptState.NOT_ASKED, 0, t0, null, false, waitSeven, t0 + 6 * 86_400L))
        assertTrue(NewsletterDesk.mayOffer(PromptState.NOT_ASKED, 0, t0, null, false, waitSeven, t0 + 7 * 86_400L))
    }

    @Test
    fun askFlow6Old300StateLaterWithAskCount1RemindsAfterThreeDays() {
        val t0 = 1_700_000_000L
        resetTestState(t0)
        // Old prefs with asked="3.0" no longer block NewsRules.ready.
        assertTrue(NewsRules.ready(opens = 5, routed = true, stage = Stage.OFF))

        val t0Iso = Instant.ofEpochSecond(t0).toString()
        val seenIso = Instant.ofEpochSecond(t0 - 86_400L).toString()
        storage.set(
            """{"schema_version":1,"install_id":"11111111-1111-4111-8111-111111111111","state":"later","ask_count":1,"first_seen_at":"$seenIso","deferred_at":"$t0Iso","last_sync_at":"$t0Iso","config":{"api_version":1,"project":{"public_signup":true},"prompt_policy":{"first_ask_after_days":0,"reask_after_days":30,"max_asks":2}}}""",
        )

        // 2d 23h after deferred_at: no card, no request.
        nowSecs = t0 + 2 * 86_400L + 23 * 3600L
        val early = desk("3.0.0")
        assertFalse(early.update().mayAsk)
        assertFalse(early.refresh(false).mayAsk)
        assertTrue(asked.isEmpty())

        // 3d after deferred_at: reminder is ready.
        nowSecs = t0 + NewsletterDesk.REMIND_AFTER
        val due = desk("3.0.0")
        assertTrue(due.update().mayAsk)
    }

    @Test
    fun askFlow7BuildChannelInSubscribeBodyFromCardAndSettings() {
        for ((version, expected) in listOf(
            "3.0.0-beta.2" to "beta",
            "3.0.0-rc.1" to "beta",
            "3.0.0-alpha.1" to "beta",
            "3.0.0" to "stable",
        )) {
            for (fromCard in listOf(true, false)) {
                resetTestState()
                val d = desk(version)
                if (fromCard) {
                    say(200, """{"ok":true,"project":{"public_signup":true}}""")
                    assertTrue(d.refresh(false).mayAsk)
                    d.shown()
                }
                say(200, """{"ok":true,"next":"check_email"}""")
                assertEquals(Stage.CONFIRM, d.subscribe("you@example.com", "").stage)
                val subReq = asked.first { it.url.endsWith("/v1/subscribe") }
                val body = JSONObject(subReq.body!!)
                assertEquals("version=$version fromCard=$fromCard", expected, body.getString("build_channel"))
            }
        }
    }

    @Test
    fun askFlow8StatusLineTextAfterAllThreeDismissals() {
        // B (first Maybe later), C (second Maybe later), and D (Don't ask again) all use the same status line.
        assertEquals("You can subscribe any time in Settings.", NewsRules.DISMISSED_STATUS)
    }
}
