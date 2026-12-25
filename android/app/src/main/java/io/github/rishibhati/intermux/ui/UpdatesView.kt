package io.github.rishibhati.intermux.ui

import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import io.github.rishibhati.intermux.update.Update
import io.github.rishibhati.intermux.update.Updates

/** A newer InterMux: the line at the bottom of Routes, the sheet on how to get it, and Settings > Updates. */
object UpdatesView {
    /** Like the status line, which goes first. Settings has its own section, so not there. */
    fun notice(a: MainActivity): View? {
        val update = a.core.updates.notice ?: return null
        if (a.page != Page.ROUTES || (!a.wide && a.selection != null)) return null
        val ui = a.ui
        val color = ui.p.focus
        return ui.row(gap = 8).apply {
            background = if (ui.p.material) ui.rect(Palette.alpha(color, 0.12f), 16f)
            else ui.rect(Palette.alpha(color, 0.065f), 5f, Palette.alpha(color, 0.18f))
            setPadding(ui.dp(9), ui.dp(4), ui.dp(4), ui.dp(4))
            minimumHeight = ui.dp(48)
            addView(ui.copy("InterMux $update is available.", 13f, 500, color).apply { setPadding(0, ui.dp(6), 0, ui.dp(6)) }, ui.weighted())
            addView(ui.button("Update…") { sheet(a, update) })
        }
    }

    /** What is new and how to get it. InterMux only opens the page; Android installs the download. */
    fun sheet(a: MainActivity, update: Update) {
        val ui = a.ui
        val updates = a.core.updates
        val c = Overlays.card(a, "Update InterMux", "Version $update is available. You have ${updates.current}.")
        if (update.summary.isNotEmpty()) c.addView(ui.copy(update.summary, 14f, 450, Tone.TEXT))
        c.addView(ui.copy("Download the new APK from the release page and open it. It installs over this version and keeps your routes and settings.", 13f, 450, Tone.MUTED))
        c.addView(ui.flow(gap = 8).apply {
            addView(ui.button("Open release page", ButtonKind.PRIMARY) {
                a.closeOverlay()
                open(a, update)
            })
            if (update.key != updates.state.skipped) {
                addView(ui.button("Skip this version") {
                    a.closeOverlay()
                    updates.change(updates.state.copy(skipped = update.key))
                })
            }
        }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        a.showOverlay(c, sheet = true)
    }

    private fun open(a: MainActivity, update: Update) {
        try {
            a.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(update.notesUrl)))
        } catch (e: ActivityNotFoundException) {
            a.say("No browser could open ${update.notesUrl}", problem = true)
        }
    }

    /** The rows of Settings > Updates. */
    fun rows(a: MainActivity): List<View> {
        val ui = a.ui
        val updates = a.core.updates
        val state = updates.state
        val update = updates.found
        val (title, hint) = status(updates.current, update, updates.checking, updates.failed, state.lastCheck, Updates.now(),
            skipped = update != null && update.key == state.skipped)
        val status = ui.col(gap = 6).apply {
            setPadding(ui.dp(14), ui.dp(14), ui.dp(14), ui.dp(8))
            addView(ui.caption(title, hint).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE })
            addView(ui.flow().apply {
                if (update != null) addView(ui.button("Update…", ButtonKind.PRIMARY) { sheet(a, update) })
                addView(ui.button("Check now", enabled = !updates.checking) { updates.check() })
            }, ui.fill())
        }
        return listOf(
            status,
            ui.switchRow(
                "Check for updates when InterMux opens",
                "Reads one public file on GitHub, at most once a day. It sends nothing about you or this device.",
                state.checkOnOpen, true,
            ) { updates.change(state.copy(checkOnOpen = !state.checkOnOpen)) },
            ui.switchRow(
                "Include beta versions", "Betas arrive earlier and are tested less.",
                updates.includesBeta, true,
            ) { updates.change(state.copy(includeBeta = !updates.includesBeta)) },
        )
    }

    /** The first row's title and hint. Times are Unix seconds. */
    fun status(current: String, update: Update?, checking: Boolean, failed: Boolean, lastCheck: Long, now: Long, skipped: Boolean): Pair<String, String> {
        val title = when {
            checking -> "Checking…"
            update != null -> "InterMux $update is available"
            failed -> "Could not check for updates"
            lastCheck > 0 -> "InterMux is up to date"
            else -> "InterMux $current"
        }
        var hint = if (lastCheck <= 0) "Not checked yet" else {
            val ago = Words.ago(lastCheck.toDouble(), now.toDouble())
            "Last checked " + if (ago == "1 days ago") "1 day ago" else ago
        }
        if (failed && update != null) hint = "Could not check just now. $hint"
        if (skipped) hint += ". You skipped this version."
        return title to hint
    }
}
