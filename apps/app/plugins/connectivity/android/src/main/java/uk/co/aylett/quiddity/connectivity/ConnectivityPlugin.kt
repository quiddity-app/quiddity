package uk.co.aylett.quiddity.connectivity

import android.app.Activity
import android.webkit.WebView
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Plugin

/**
 * Starts watching Android's default network with the activity, so that the
 * library hears of a change, a phone moving from wifi to mobile data, say,
 * wherever the app is: on screen, or put away with its network still up. See
 * `docs/Background.md`.
 */
@TauriPlugin
class ConnectivityPlugin(private val activity: Activity) : Plugin(activity) {
    override fun load(webView: WebView) {
        Connectivity.start(activity.applicationContext)
    }
}
