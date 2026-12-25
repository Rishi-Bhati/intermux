package io.github.rishibhati.intermux.bridge

import android.content.Context
import android.content.Intent
import android.net.Uri
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.VpnState
import io.github.rishibhati.intermux.apps.AppCatalog
import io.github.rishibhati.intermux.net.SimPermission
import io.github.rishibhati.intermux.vpn.VpnConsent
import java.io.File
import org.json.JSONArray
import org.json.JSONObject

/** The real [Host]: package manager, VPN consent, share sheet. */
class AndroidHost(
    private val context: Context,
    private val catalog: AppCatalog,
    private val reports: Reports,
    private val core: Core,
) : Host {
    override fun apps(): JSONArray {
        val out = JSONArray()
        for (a in catalog.list()) out.put(appJson(a.label, a.packageName, a.uid))
        return out
    }

    override fun resolveApp(pkg: String): JSONObject? = catalog.resolve(pkg)?.let { appJson(it.label, it.packageName, it.uid) }

    /** Same keys as the desktop `apps` op; `path` carries the package name. */
    private fun appJson(label: String, pkg: String, uid: Int): JSONObject = JSONObject()
        .put("name", label).put("path", pkg).put("package", pkg).put("uid", uid)
        .put("description", "").put("icon", JSONObject.NULL)
        .put("bindable", true).put("reason", "").put("recent", false)

    override fun uid(pkg: String): Int = catalog.uid(pkg)

    override fun launch(pkg: String): Boolean = catalog.launch(pkg)

    override fun needsSetup(): Boolean = VpnConsent.missing(context)

    override fun requestSetup(done: (Boolean) -> Unit): Boolean = VpnConsent.request(context) { granted ->
        core.pushPlatformState()
        done(granted)
    }

    override fun saveReport(snapshotJson: String): String =
        reports.save(snapshotJson, core.monitor.latest(), core.engine).absolutePath

    override fun shareReport(path: String?): Boolean {
        val file = if (path != null) reports.find(path) else reports.latest()
        return file != null && share(file, "application/zip", "InterMux report")
    }

    override fun shareLog(): Boolean {
        val snapshot = core.engine.call("""{"op":"snapshot","args":{}}""")
        val file = reports.logCopy(snapshot, core.monitor.latest()) ?: return false
        return share(file, "text/plain", "InterMux log")
    }

    private fun share(file: File, type: String, title: String): Boolean {
        val uri = Uri.parse("content://${context.packageName}.reports/${file.name}")
        val send = Intent(Intent.ACTION_SEND)
            .setType(type)
            .putExtra(Intent.EXTRA_STREAM, uri)
            .putExtra(Intent.EXTRA_SUBJECT, title)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = android.content.ClipData.newRawUri(title, uri)
        val chooser = Intent.createChooser(send, title)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        return try {
            context.startActivity(chooser)
            true
        } catch (e: RuntimeException) {
            false
        }
    }

    override fun simDetails(): String = core.sims.read().details

    override fun requestSimDetails(done: (Boolean) -> Unit): Boolean = SimPermission.request(context) { granted ->
        core.onSimPermissionChanged()
        done(granted)
    }

    override fun vpnActive(): Boolean = VpnState.active

    override fun otherVpn(): Boolean = VpnState.otherVpn
}
