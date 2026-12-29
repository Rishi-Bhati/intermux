package io.github.rishibhati.intermux.ui

import android.content.Context
import android.view.View
import io.github.rishibhati.intermux.news.Newsletter
import io.github.rishibhati.intermux.news.Stage

/** The newsletter offer on the routes page and its panel in Settings (desktop `ui/newsletter.rs`). */
object NewsletterView {
    const val DETAIL = "A few emails a year, when InterMux has something new. Unsubscribe any time."

    /** The one-time card above the networks. The form opens in a dialog, only when asked for. */
    fun card(a: MainActivity): View {
        val ui = a.ui
        return ui.panel().apply {
            setPadding(ui.dp(15), ui.dp(15), ui.dp(15), ui.dp(9))
            addView(ui.copy("Hear about new versions", 16f, 700, Tone.TEXT).apply { isAccessibilityHeading = true })
            addView(ui.copy(DETAIL, 13f, 450, Tone.MUTED).apply { setPadding(0, ui.dp(4), 0, ui.dp(8)) })
            addView(ui.flow().apply {
                addView(ui.button("Subscribe…", ButtonKind.PRIMARY) { Overlays.newsletter(a) })
                addView(ui.button("Maybe later") { a.dismissNews { later() } })
                addView(ui.button("Don't ask again") { a.dismissNews { never() } })
            }, ui.fill())
        }
    }

    /** The word, its colour and the line for each step. */
    fun words(stage: Stage, unsubscribing: Boolean = false, hasToken: Boolean = false): Triple<String, Tone, String> =
        if (unsubscribing) {
            Triple("Unsubscribing", Tone.AMBER, "InterMux will unsubscribe you when it can reach the server.")
        } else {
            when (stage) {
                Stage.OFF -> Triple("Off", Tone.FAINT, DETAIL)
                Stage.QUEUED -> Triple("Waiting", Tone.AMBER, "InterMux will finish signing you up when it can reach the server.")
                Stage.BROWSER -> Triple("One more step", Tone.AMBER, "Finish signing up in your browser.")
                Stage.CONFIRM -> Triple("Confirm by email", Tone.AMBER, "Open the email we sent you and confirm. If you don't, you won't be signed up.")
                Stage.SUBSCRIBED -> if (hasToken) {
                    Triple("On", Tone.GREEN, "You get InterMux news by email. You can unsubscribe here any time.")
                } else {
                    Triple("On", Tone.GREEN, "To change what you get or to unsubscribe, use the link in any of our emails.")
                }
            }
        }

    /** The buttons of the Settings panel. */
    fun actions(a: MainActivity, stage: Stage): List<View> {
        val ui = a.ui
        val another = { ui.button("Use another address") { Overlays.newsletter(a) } }
        fun page(label: String, open: Newsletter.(Context) -> Boolean) =
            ui.button(label) { if (!a.core.news.open(a)) a.say("No browser is installed.", problem = true) }
        val cancel = {
            if (a.core.news.cancelling) ui.button("Cancelling…", enabled = false) {}
            else ui.button("Cancel sign-up") {
                a.core.news.cancel()
                a.render()
            }
        }
        if (a.core.news.unsubscribing) {
            val retry = if (a.core.news.cancelling) ui.button("Trying…", enabled = false) {}
            else ui.button("Try again") {
                a.core.news.cancel()
                a.render()
            }
            return listOf(retry, another())
        }
        return when (stage) {
            Stage.OFF -> listOf(ui.button("Subscribe…") { Overlays.newsletter(a) })
            Stage.QUEUED -> listOf(cancel())
            Stage.BROWSER -> listOf(page("Open sign-up page", Newsletter::openSignUp), another(), cancel())
            Stage.CONFIRM -> listOf(another(), cancel())
            Stage.SUBSCRIBED -> if (a.core.news.hasToken) {
                listOf(
                    if (a.core.news.cancelling) ui.button("Unsubscribing…", enabled = false) {}
                    else ui.button("Unsubscribe") {
                        Overlays.confirm(
                            a,
                            "Unsubscribe?",
                            "You'll stop getting InterMux news emails.",
                            "Unsubscribe",
                            false,
                        ) {
                            a.core.news.cancel()
                            a.render()
                        }
                    },
                )
            } else {
                listOf(page("How to unsubscribe", Newsletter::openManage))
            }
        }
    }
}
