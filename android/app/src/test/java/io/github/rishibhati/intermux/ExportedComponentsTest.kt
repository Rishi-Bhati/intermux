package io.github.rishibhati.intermux

import android.appwidget.AppWidgetManager
import android.content.Intent
import android.os.BadParcelableException
import io.github.rishibhati.intermux.widget.Links
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element

/**
 * What other apps can reach, read from the finished manifests (the libraries' entries included).
 * A new open component has to be added here by hand.
 */
class ExportedComponentsTest {
    private companion object {
        const val APP = "io.github.rishibhati.intermux"
        const val ANDROID = "http://schemas.android.com/apk/res/android"
        val KINDS = listOf("activity", "activity-alias", "service", "receiver", "provider")

        /** Component to the permission a caller needs ("" = none), and why it is open. */
        val OPEN = mapOf(
            // The launcher starts it. It ignores every extra unless it was started as LinkActivity.
            "$APP.ui.MainActivity" to "",
            // Some launchers start it themselves. A tap in it picks the app of one of our own widgets.
            "$APP.widget.AppSwitchSetupActivity" to "",
            // The launcher reads the widgets' icons itself. Read-only, and the file names are random.
            "$APP.widget.WidgetIconProvider" to "",
            // Quick Settings binds it; only Android holds this permission.
            "$APP.vpn.IntermuxTileService" to "android.permission.BIND_QUICK_SETTINGS_TILE",
            // AndroidX's profile installer: adb only.
            "androidx.profileinstaller.ProfileInstallReceiver" to "android.permission.DUMP",
        )

        /** Debug builds only, and only adb holds DUMP. */
        val OPEN_IN_DEBUG = mapOf("$APP.debug.DebugOpReceiver" to "android.permission.DUMP")
    }

    private fun manifest(build: String): Element {
        val path = System.getProperty("intermux.manifest.$build") ?: error("the build did not pass the $build manifest")
        val factory = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }
        return factory.newDocumentBuilder().parse(File(path)).documentElement
    }

    private fun components(build: String): List<Element> {
        val root = manifest(build)
        return KINDS.flatMap { kind ->
            val nodes = root.getElementsByTagName(kind)
            List(nodes.length) { nodes.item(it) as Element }
        }.also { assertTrue("no components in the $build manifest", it.isNotEmpty()) }
    }

    private fun Element.attr(name: String): String = getAttributeNS(ANDROID, name)

    private fun Element.children(name: String): List<Element> {
        val nodes = getElementsByTagName(name)
        return List(nodes.length) { nodes.item(it) as Element }
    }

    /** Exported, or without a word about it although an intent filter would open it by default. */
    private fun open(e: Element): Boolean = when (e.attr("exported")) {
        "true" -> true
        "false" -> false
        else -> e.children("intent-filter").isNotEmpty()
    }

    private fun check(build: String, expected: Map<String, String>) =
        assertEquals("$build: what other apps can reach", expected.toSortedMap(), components(build).filter(::open).associate { it.attr("name") to it.attr("permission") }.toSortedMap())

    @Test fun releaseOpensOnlyWhatIsListed() = check("release", OPEN)

    @Test fun debugOpensOnlyWhatIsListed() = check("debug", OPEN + OPEN_IN_DEBUG)

    @Test fun whatActsWithoutAskingIsClosed() {
        for (build in listOf("debug", "release")) {
            val all = components(build).associateBy { it.attr("name") }
            for (name in listOf(".widget.ShortcutActivity", ".widget.MovePickerActivity", ".widget.AppSwitchWidget", ".vpn.IntermuxVpnService", ".bridge.ReportProvider")) {
                assertEquals("$build $name", "false", all.getValue(APP + name).attr("exported"))
            }
        }
    }

    @Test fun theOpenDoorOfMainActivityIsTheLauncherOnly() {
        for (build in listOf("debug", "release")) {
            val main = components(build).single { it.attr("name") == "$APP.ui.MainActivity" }
            assertEquals(listOf("android.intent.action.MAIN"), main.children("action").map { it.attr("name") })
            assertEquals(listOf("android.intent.category.LAUNCHER"), main.children("category").map { it.attr("name") })
            assertTrue(main.children("data").isEmpty())
        }
    }

    /** InterMux's screens have a task of their own. */
    @Test fun screensHaveATaskOfTheirOwn() {
        for (build in listOf("debug", "release")) {
            val app = manifest(build).getElementsByTagName("application").item(0) as Element
            assertTrue(app.hasAttributeNS(ANDROID, "taskAffinity"))
            assertEquals("", app.attr("taskAffinity"))
            assertFalse(app.attr("allowTaskReparenting") == "true")
            for (e in components(build).filter { it.tagName == "activity" }) {
                assertEquals("$build ${e.attr("name")}", "", e.attr("taskAffinity"))
                assertFalse("$build ${e.attr("name")}", e.attr("allowTaskReparenting") == "true")
            }
        }
    }

    @Test fun releaseHasNoDebugHelpers() {
        val app = manifest("release").getElementsByTagName("application").item(0) as Element
        assertFalse(app.attr("debuggable") == "true")
        assertFalse(app.attr("testOnly") == "true")
        assertEquals(emptyList<String>(), components("release").map { it.attr("name") }.filter { it.startsWith("$APP.debug.") })
    }

    /** Extras that cannot be read name no widget. */
    @Test fun unreadableExtrasAreNoWidget() {
        val unreadable = object : Intent() {
            override fun getIntExtra(name: String?, defaultValue: Int): Int = throw BadParcelableException("ClassNotFoundException when unmarshalling")
        }
        assertEquals(AppWidgetManager.INVALID_APPWIDGET_ID, Links.widgetId(unreadable))
    }

    @Test fun linksWorkOnlyUnderTheClosedName() {
        for (build in listOf("debug", "release")) {
            val alias = components(build).single { it.attr("name") == Links.LINK_ACTIVITY }
            assertEquals("activity-alias", alias.tagName)
            assertEquals("false", alias.attr("exported"))
            assertEquals("$APP.ui.MainActivity", alias.attr("targetActivity"))
        }
        assertTrue(Links.trusted(Links.LINK_ACTIVITY))
        assertFalse(Links.trusted("$APP.ui.MainActivity"))
        assertFalse(Links.trusted(null))
    }
}
