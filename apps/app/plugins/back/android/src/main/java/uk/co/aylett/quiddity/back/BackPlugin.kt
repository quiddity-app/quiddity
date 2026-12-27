package uk.co.aylett.quiddity.back

import android.app.Activity
import android.app.Application
import android.os.Bundle
import app.tauri.AppPlugin
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Plugin
import app.tauri.plugin.PluginManager

/**
 * Gives each activity its own back handler.
 *
 * Tauri makes its plugins once for a process, and [AppPlugin], which hears the
 * back gesture, only asks the activity it was made with for it. Android can make
 * the activity again in the same process (for a new font size, say), and nobody
 * has asked that one, so the gesture leaves the app whatever the page is
 * listening for.
 *
 * To go once Tauri does this itself: https://github.com/tauri-apps/tauri/pull/16855
 */
@TauriPlugin
class BackPlugin(activity: Activity) : Plugin(activity) {
    init {
        activity.application.registerActivityLifecycleCallbacks(EachActivity(activity.javaClass))
    }
}

/**
 * Puts a new [AppPlugin] in place of the last whenever a [page] activity is
 * made. That is before its webview is, so Tauri loads the plugin with it.
 */
private class EachActivity(private val page: Class<out Activity>) : Application.ActivityLifecycleCallbacks {
    override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
        // Libraries have activities of their own, which don't show the page.
        if (activity.javaClass == page) {
            PluginManager.load(null, "app", AppPlugin(activity), "null")
        }
    }

    override fun onActivityStarted(activity: Activity) = Unit

    override fun onActivityResumed(activity: Activity) = Unit

    override fun onActivityPaused(activity: Activity) = Unit

    override fun onActivityStopped(activity: Activity) = Unit

    override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

    override fun onActivityDestroyed(activity: Activity) = Unit
}
