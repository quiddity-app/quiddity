package uk.co.aylett.quiddity.connectivity

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkCapabilities

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NetworkWatcherTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val manager = context.getSystemService(ConnectivityManager::class.java)
    private val told = mutableListOf<Unit>()
    private val watcher = NetworkWatcher(manager, report = { told += Unit })

    private fun network(id: Int): Network = ShadowNetwork.newInstance(id)

    private fun capabilities(validated: Boolean, vararg transports: Int): NetworkCapabilities {
        val capabilities = ShadowNetworkCapabilities.newInstance()
        val shadow = shadowOf(capabilities)
        if (validated) shadow.addCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
        for (transport in transports) shadow.addTransportType(transport)
        return capabilities
    }

    @Test
    fun watchesTheDefaultNetworkOnceAndStopsWhenAsked() {
        watcher.start()
        watcher.start()
        assertEquals(setOf(watcher.callback), shadowOf(manager).networkCallbacks)

        watcher.stop()
        assertTrue(shadowOf(manager).networkCallbacks.isEmpty())
        watcher.stop()
    }

    @Test
    fun tellsOnceANetworkHasAddressesAndAgainWhenSomethingAboutItMoves() {
        val wifi = network(1)

        watcher.callback.onAvailable(wifi)
        assertEquals("addresses come after it is available", 0, told.size)

        watcher.callback.onLinkPropertiesChanged(wifi, linkProperties("192.0.2.7"))
        assertEquals(1, told.size)

        watcher.callback.onLinkPropertiesChanged(wifi, linkProperties("192.0.2.7"))
        assertEquals("nothing moved", 1, told.size)

        watcher.callback.onCapabilitiesChanged(
            wifi,
            capabilities(validated = true, NetworkCapabilities.TRANSPORT_WIFI),
        )
        assertEquals("the internet was found past it", 2, told.size)
    }

    @Test
    fun aSwitchOfNetworkIsToldOnceItHasAddresses() {
        val wifi = network(1)
        val mobile = network(2)
        watcher.callback.onLinkPropertiesChanged(wifi, linkProperties("192.0.2.7"))

        watcher.callback.onAvailable(mobile)
        watcher.callback.onLinkPropertiesChanged(mobile, linkProperties("198.51.100.7"))
        watcher.callback.onLost(wifi)

        assertEquals(2, told.size)
    }

    @Test
    fun aNetworkComingBackAfterBeingLostIsTold() {
        val wifi = network(1)
        watcher.callback.onLinkPropertiesChanged(wifi, linkProperties("192.0.2.7"))

        watcher.callback.onLost(wifi)
        watcher.callback.onAvailable(wifi)
        watcher.callback.onLinkPropertiesChanged(wifi, linkProperties("192.0.2.7"))

        assertEquals(2, told.size)
    }

    @Test
    fun aFailureToTellDoesNotReachTheSystem() {
        val failing = NetworkWatcher(manager, report = { throw UnsatisfiedLinkError("no library") })

        failing.callback.onLinkPropertiesChanged(network(1), linkProperties("192.0.2.7"))

        assertFalse(told.isNotEmpty())
    }
}
