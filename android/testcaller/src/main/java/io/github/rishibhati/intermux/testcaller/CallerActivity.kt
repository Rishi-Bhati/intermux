package io.github.rishibhati.intermux.testcaller

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.content.pm.LauncherApps
import android.net.Uri
import android.os.Bundle
import android.os.Parcel
import android.os.Parcelable
import android.os.Process
import java.io.File

/**
 * An app like any other on the phone, with its own user id: it sends requests to InterMux, and
 * `scripts/e2e-android.sh` checks the VPN and the routes after them. As the launcher it also uses
 * InterMux's shortcuts. The outcome goes to `files/result`.
 */
class CallerActivity : Activity() {
    private val out = StringBuilder()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val job = intent.getStringExtra("job") ?: return
        val id = intent.getStringExtra("id").orEmpty()
        when (job) {
            "requests" -> requests(id)
            // One start per job: of several activities started together, Android may create only the last.
            "widget-setup" -> attempt(job) { startActivity(widgetSetup().putExtra("appWidgetId", STRANGE_WIDGET)) }
            "widget-setup-unreadable" -> attempt(job) { startActivity(unreadable(widgetSetup())) }
            "turn-on" -> turnOn()
            "shortcuts" -> attempt("list") { shortcuts().forEach { out.appendLine("shortcut $it") } }
            "pin" -> attempt("pin") { launcher().pinShortcuts(TARGET, listOf(id), Process.myUserHandle()) }
            "start" -> attempt("start") { launcher().startShortcut(TARGET, id, null, null, Process.myUserHandle()) }
        }
        out.appendLine("done")
        val file = File(filesDir, "result.new")
        file.writeText(out.toString())
        file.renameTo(File(filesDir, "result"))
    }

    /** Requests about the VPN, about [app], and for a file. */
    private fun requests(app: String) {
        attempt("turn-off") { startActivity(shortcut("TURN_OFF_VPN")) }
        attempt("open-through") { startActivity(shortcut("OPEN_THROUGH").putExtra("${EXTRA}APP", app).putExtra("${EXTRA}LANE", "wlan0")) }
        attempt("link") { startActivity(to("ui.LinkActivity").putExtra("${EXTRA}ACTION", "consent")) }
        attempt("move-sheet") { startActivity(to("widget.MovePickerActivity").putExtra("${EXTRA}APP", app)) }
        attempt("service-stop") { startForegroundService(to("vpn.IntermuxVpnService").setAction("$TARGET.STOP")) }
        attempt("service-move") {
            startForegroundService(
                to("vpn.IntermuxVpnService").setAction("$TARGET.WIDGET_OP").putExtra("${EXTRA}OP", "switch").putExtra("${EXTRA}APP", app),
            )
        }
        attempt("reports") { contentResolver.openInputStream(Uri.parse("content://$TARGET.reports/intermux-log.txt"))?.close() }
        // Android drops a broadcast to a closed receiver without telling the sender.
        attempt("widget-app") {
            sendBroadcast(
                to("widget.AppSwitchWidget").setAction("$TARGET.action.SWITCH_PINNED")
                    .putExtra("appWidgetId", STRANGE_WIDGET).putExtra("${EXTRA}APP", app).putExtra("${EXTRA}NAME", "Something else"),
            )
        }
        attempt("unreadable") { startActivity(unreadable(to("ui.MainActivity"))) }
    }

    private fun widgetSetup() = to("widget.AppSwitchSetupActivity")

    /** InterMux does not have this class, so it cannot read these extras. */
    private fun unreadable(intent: Intent) = intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK).putExtra("appWidgetId", OnlyHere())

    /** Requests to turn the VPN on. InterMux's own window may open, like from the launcher. */
    private fun turnOn() {
        attempt("turn-on") { startActivity(shortcut("TURN_ON_VPN")) }
        attempt("service-on") { startForegroundService(to("vpn.IntermuxVpnService").setAction("$TARGET.TURN_ON")) }
        attempt("window") { startActivity(to("ui.MainActivity").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK).putExtra("${EXTRA}ACTION", "consent")) }
    }

    private fun attempt(name: String, what: () -> Unit) {
        val outcome = try {
            what()
            "sent"
        } catch (e: SecurityException) {
            "refused"
        } catch (e: Exception) {
            "failed: $e"
        }
        out.appendLine("$name $outcome")
    }

    private fun to(name: String) = Intent().setComponent(ComponentName(TARGET, "$TARGET.$name"))

    private fun shortcut(action: String) = to("widget.ShortcutActivity").setAction("$TARGET.action.$action")

    private fun launcher() = getSystemService(LauncherApps::class.java)

    private fun shortcuts(): List<String> {
        val query = LauncherApps.ShortcutQuery().setPackage(TARGET).setQueryFlags(
            LauncherApps.ShortcutQuery.FLAG_MATCH_DYNAMIC or LauncherApps.ShortcutQuery.FLAG_MATCH_MANIFEST or
                LauncherApps.ShortcutQuery.FLAG_MATCH_PINNED,
        )
        return launcher().getShortcuts(query, Process.myUserHandle()).orEmpty().map { it.id }
    }

    private companion object {
        const val TARGET = "io.github.rishibhati.intermux"
        const val EXTRA = "$TARGET.extra."

        /** No widget has this id. */
        const val STRANGE_WIDGET = 4242
    }
}

/** A class only this app has. */
class OnlyHere : Parcelable {
    override fun describeContents() = 0
    override fun writeToParcel(dest: Parcel, flags: Int) = dest.writeInt(1)

    companion object {
        @JvmField val CREATOR = object : Parcelable.Creator<OnlyHere> {
            override fun createFromParcel(source: Parcel) = OnlyHere().also { source.readInt() }
            override fun newArray(size: Int): Array<OnlyHere?> = arrayOfNulls(size)
        }
    }
}
