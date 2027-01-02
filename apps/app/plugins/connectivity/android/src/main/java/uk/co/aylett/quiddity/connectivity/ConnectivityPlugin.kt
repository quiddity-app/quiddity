package uk.co.aylett.quiddity.connectivity

import android.app.Activity
import android.os.Build
import android.webkit.WebView
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/** Not in a companion: the annotation on the class can't see into it. */
private const val ALIAS = "localNetwork"

/**
 * Starts watching Android's default network with the activity, so that the
 * library hears of a change, a phone moving from wifi to mobile data, say,
 * wherever the app is: on screen, or put away with its network still up. See
 * `docs/Background.md`.
 *
 * Also asks for the local network, which the shell does and the page's Devices
 * screen asks it to.
 */
@TauriPlugin(permissions = [Permission(strings = [LocalNetwork.PERMISSION], alias = ALIAS)])
class ConnectivityPlugin(private val activity: Activity) : Plugin(activity) {
    override fun load(webView: WebView) {
        Connectivity.start(activity.applicationContext)
        report()
    }

    /** Says how the local network stands, and tells the library. */
    @Command
    fun localNetwork(invoke: Invoke) {
        answer(invoke)
    }

    /** Asks the user, if the system will still put the question. */
    @Command
    fun allowLocalNetwork(invoke: Invoke) {
        if (state() == LocalNetwork.State.Askable) {
            requestPermissionForAlias(ALIAS, invoke, "afterAsking")
        } else {
            answer(invoke)
        }
    }

    @PermissionCallback
    fun afterAsking(invoke: Invoke) {
        answer(invoke)
    }

    private fun state(): LocalNetwork.State =
        LocalNetwork.state(Build.VERSION.SDK_INT, getPermissionState(ALIAS)?.toString())

    private fun report(): LocalNetwork.State =
        state().also { Connectivity.backend.localNetwork(LocalNetwork.usable(it)) }

    private fun answer(invoke: Invoke) {
        invoke.resolve(JSObject().put("state", report().wire))
    }
}
