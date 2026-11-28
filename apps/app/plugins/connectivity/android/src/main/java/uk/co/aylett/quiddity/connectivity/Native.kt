package uk.co.aylett.quiddity.connectivity

import android.content.Context
import android.net.ConnectivityManager

/**
 * The app's library, which is the graph and the network. The name is what
 * `apps/app/src-tauri/src/android.rs` exports
 * (`Java_uk_co_aylett_quiddity_connectivity_Native_networkChanged`), so
 * changing one means changing the other.
 *
 * Nothing but [NativeBackend] calls it, so that everything else can be tested
 * without the library, which only an Android process has.
 */
object Native {
    init {
        // Loaded here as well as by the activity: the first thing the system
        // says about the network may come before the activity has loaded it.
        System.loadLibrary("quiddity_app_lib")
    }

    /**
     * Tells the library the device's network may have changed, so that it
     * rebinds its endpoint and dials the devices it had given up on for a
     * while. Returns at once, which the system's thread needs it to.
     */
    @JvmStatic
    external fun networkChanged()
}

/** What the plugin asks of the library, so that tests can stand in for it. */
fun interface ConnectivityBackend {
    fun networkChanged()
}

/** The library itself, through JNI. */
class NativeBackend : ConnectivityBackend {
    override fun networkChanged() = Native.networkChanged()
}

/**
 * What the plugin's classes use, which a test replaces. **It is the process's,
 * not the activity's**: the library's network goes on when the activity is
 * destroyed and made again (turning the screen, say), so the watching must
 * too, and each activity that loads the plugin finds it already started.
 */
object Connectivity {
    @Volatile
    var backend: ConnectivityBackend = NativeBackend()

    private var watcher: NetworkWatcher? = null

    /** Starts watching the default network, once for the process. */
    @Synchronized
    fun start(context: Context) {
        if (watcher != null) return
        val manager = context.applicationContext.getSystemService(ConnectivityManager::class.java)
            ?: return
        watcher = NetworkWatcher(manager).also { it.start() }
    }

    /** Stops watching. Nothing in the app does: it is for a test to start again. */
    @Synchronized
    fun stop() {
        watcher?.stop()
        watcher = null
    }
}
