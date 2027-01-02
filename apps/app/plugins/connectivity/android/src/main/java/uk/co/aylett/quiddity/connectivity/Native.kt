package uk.co.aylett.quiddity.connectivity

import android.content.Context
import android.net.ConnectivityManager
import android.net.wifi.WifiManager
import android.util.Log

/**
 * The app's library, which is the graph and the network. The name is what
 * `apps/app/src-tauri/src/android.rs` exports
 * (`Java_uk_co_aylett_quiddity_connectivity_Native_networkChanged`), so
 * changing one means changing the other.
 *
 * Nothing but [NativeBackend] calls it (apart from the library calling
 * [setMulticast]), so that everything else can be tested without the library,
 * which only an Android process has.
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

    /**
     * Gives the library the means to call [setMulticast], and has it say at
     * once whether it is listening, since its endpoint may have come up before
     * this was called.
     */
    @JvmStatic
    external fun attach()

    /**
     * Tells the library whether the system lets the app use the local network,
     * so that it looks for devices there only once it may.
     */
    @JvmStatic
    external fun localNetwork(allowed: Boolean)

    /**
     * Called by the library when its endpoint starts listening (`held`) and when
     * it stops: the multicast lock is held for exactly that long. On a thread
     * of the library's, not the system's.
     */
    @JvmStatic
    fun setMulticast(held: Boolean) = Connectivity.setMulticast(held)
}

/** What the plugin asks of the library, so that tests can stand in for it. */
interface ConnectivityBackend {
    fun networkChanged()

    fun attach()

    fun localNetwork(allowed: Boolean)
}

/** The library itself, through JNI. */
class NativeBackend : ConnectivityBackend {
    override fun networkChanged() = Native.networkChanged()

    override fun attach() = Native.attach()

    override fun localNetwork(allowed: Boolean) = Native.localNetwork(allowed)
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
    private var multicast: WifiManager.MulticastLock? = null
    private var app: Context? = null
    private var listening = false

    /** Starts watching the default network, once for the process. */
    fun start(context: Context) {
        if (!begin(context)) return
        // The library says whether it is listening, now and whenever that changes.
        // Not under the monitor: the library calls [setMulticast], which takes it,
        // while holding a lock of its own that this call takes too, so holding
        // the monitor here would have each wait for the other.
        backend.attach()
    }

    @Synchronized
    private fun begin(context: Context): Boolean {
        if (watcher != null) return false
        val app = context.applicationContext
        val manager = app.getSystemService(ConnectivityManager::class.java) ?: return false
        watcher = NetworkWatcher(manager).also { it.start() }
        this.app = app
        if (listening) holdMulticast()
        return true
    }

    /**
     * The library is listening ([held]) or has stopped: the lock is held for that
     * long. If it says so before [start] has run, [start] takes the lock then.
     */
    @Synchronized
    fun setMulticast(held: Boolean) {
        listening = held
        if (held) holdMulticast() else releaseMulticast()
    }

    /** Stops watching. Nothing in the app does: it is for a test to start again. */
    @Synchronized
    fun stop() {
        watcher?.stop()
        watcher = null
        app = null
        listening = false
        releaseMulticast()
    }

    /**
     * Android's wifi chip drops multicast packets to save power unless an app
     * holds a multicast lock, and mDNS (how the library finds devices on the
     * same network without a relay) is multicast. Held while the library's
     * endpoint is listening and no longer: the lock costs some battery on wifi,
     * and nothing elsewhere.
     */
    private fun holdMulticast() {
        val app = app ?: return
        if (multicast != null) return
        try {
            val wifi = app.getSystemService(WifiManager::class.java) ?: return
            multicast = wifi.createMulticastLock("quiddity-mdns").apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (e: RuntimeException) {
            // No permission: devices on the same network are then found through
            // the relay, as before.
            Log.w("QuiddityConnectivity", "Couldn't take the multicast lock", e)
        }
    }

    private fun releaseMulticast() {
        multicast?.release()
        multicast = null
    }
}
