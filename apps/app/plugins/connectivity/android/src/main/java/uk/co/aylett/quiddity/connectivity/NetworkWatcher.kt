package uk.co.aylett.quiddity.connectivity

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.util.Log

/**
 * Watches Android's default network and says when it changes: only what the
 * system says is turned into the plain values [ChangeFilter] decides on, so
 * that it has nothing of Android in it. iroh can't see the network change on
 * Android (its network changes aren't visible to native code), and the page
 * saying so only runs when the app is on screen.
 */
class NetworkWatcher(
    private val manager: ConnectivityManager,
    private val filter: ChangeFilter = ChangeFilter(),
    private val report: () -> Unit = { Connectivity.backend.networkChanged() },
) {
    /** What the system calls, which a test calls too. */
    internal val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (filter.available(network.networkHandle)) tell()
        }

        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            val validated = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
            if (filter.capabilities(network.networkHandle, validated, transports(capabilities))) tell()
        }

        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            val addresses = properties.linkAddresses.mapNotNull { it.address?.hostAddress }.toSet()
            if (filter.addresses(network.networkHandle, addresses)) tell()
        }

        override fun onLost(network: Network) {
            filter.lost(network.networkHandle)
        }
    }

    private var started = false

    /** Starts watching. A second call does nothing. */
    @Synchronized
    fun start() {
        if (started) return
        try {
            // The default network is the one the app's traffic goes over, which
            // is the one to find the other devices by. It tells of the current
            // one at once, so a watch started late hears of it too.
            manager.registerDefaultNetworkCallback(callback)
            started = true
        } catch (e: RuntimeException) {
            // No permission, or the system has no room for another callback:
            // the page's `online` event and being shown again still tell it.
            Log.w(TAG, "Couldn't watch the network for changes", e)
        }
    }

    @Synchronized
    fun stop() {
        if (!started) return
        started = false
        try {
            manager.unregisterNetworkCallback(callback)
        } catch (e: IllegalArgumentException) {
            // Not registered after all: nothing to undo.
            Log.w(TAG, "The network callback was already gone", e)
        }
    }

    /** The kinds of transport (wifi, cellular...) a network has: 0 to 8 as of Android 12. */
    private fun transports(capabilities: NetworkCapabilities): Set<Int> =
        (0..MAX_TRANSPORT).filter { capabilities.hasTransport(it) }.toSet()

    private fun tell() {
        // On the system's thread: anything thrown there ends the app, and
        // being unable to say a network changed is no reason to.
        try {
            report()
        } catch (e: Throwable) {
            Log.w(TAG, "Couldn't tell the library the network changed", e)
        }
    }

    private companion object {
        const val TAG = "QuiddityConnectivity"
        const val MAX_TRANSPORT = 8
    }
}
