package uk.co.aylett.quiddity.connectivity

import android.app.Activity
import android.net.ConnectivityManager
import android.webkit.WebView
import androidx.test.core.app.ApplicationProvider
import app.tauri.plugin.Invoke
import app.tauri.plugin.PluginHandle
import app.tauri.plugin.PluginManager
import com.fasterxml.jackson.databind.ObjectMapper
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetwork

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ConnectivityPluginTest {
    @get:Rule
    val restore = ConnectivityRule()

    private val manager = ApplicationProvider.getApplicationContext<android.app.Application>()
        .getSystemService(ConnectivityManager::class.java)

    /** What the plugin answers a call with, which it must do once. */
    private fun answer(make: ConnectivityPlugin.(Invoke) -> Unit): String {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        val plugin = ConnectivityPlugin(activity)
        val mapper = ObjectMapper()
        // It gives itself to the plugin, which asks it about permissions.
        PluginHandle(PluginManager, "connectivity", plugin, "{}", mapper)
        val answers = mutableListOf<String>()
        val respond = { _: Long, data: String ->
            answers.add(JSONObject(data).getString("state"))
            Unit
        }
        plugin.make(Invoke(1, "localNetwork", 0, 1, respond, "{}", mapper))
        return answers.single()
    }

    @Test
    fun aSystemThatDoesNotAskSaysSoAndTellsTheLibraryItMayLook() {
        val backend = Connectivity.backend as FakeBackend
        val calls: List<ConnectivityPlugin.(Invoke) -> Unit> =
            listOf({ localNetwork(it) }, { allowLocalNetwork(it) }, { afterAsking(it) })
        for (call in calls) {
            backend.local = null
            assertEquals("unneeded", answer(call))
            assertEquals(true, backend.local)
        }
    }

    private fun load(): Activity {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        ConnectivityPlugin(activity).load(WebView(activity))
        return activity
    }

    @Test
    fun startsWatchingTheNetworkWhenTheActivityLoadsIt() {
        load()

        assertEquals(1, shadowOf(manager).networkCallbacks.size)
    }

    private val wifi = ApplicationProvider.getApplicationContext<android.app.Application>()
        .getSystemService(android.net.wifi.WifiManager::class.java)

    @Test
    fun holdsOneMulticastLockWhileTheLibraryListens() {
        load()
        assertEquals("not before it listens", 0, shadowOf(wifi).activeLockCount)

        Connectivity.setMulticast(true)
        Connectivity.setMulticast(true)
        assertEquals(1, shadowOf(wifi).activeLockCount)

        Connectivity.setMulticast(false)
        assertEquals(0, shadowOf(wifi).activeLockCount)
    }

    @Test
    fun takesTheLockAtStartIfTheLibraryWasListeningFirst() {
        Connectivity.setMulticast(true)
        assertEquals("nothing to take it with yet", 0, shadowOf(wifi).activeLockCount)

        load()
        assertEquals(1, shadowOf(wifi).activeLockCount)
    }

    @Test
    fun letsTheLibraryKnowItIsThereToBeAskedAndLetsGoWhenStopped() {
        val backend = Connectivity.backend as FakeBackend
        load()
        load()
        assertEquals(1, backend.attached)

        Connectivity.setMulticast(true)
        Connectivity.stop()
        assertEquals(0, shadowOf(wifi).activeLockCount)
    }

    @Test
    fun goesWithoutTheLockWhereWifiWillNotGiveOne() {
        val base = ApplicationProvider.getApplicationContext<android.app.Application>()
        for (trouble in WifiTroubleContext.Wifi.values()) {
            Connectivity.stop()
            Connectivity.start(WifiTroubleContext(base, trouble))
            Connectivity.setMulticast(true)
            Connectivity.setMulticast(false)
        }

        assertEquals(0, shadowOf(wifi).activeLockCount)
    }

    @Test
    fun anActivityMadeAgainFindsItAlreadyWatching() {
        load()
        load()

        assertEquals(1, shadowOf(manager).networkCallbacks.size)
    }

    @Test
    fun tellsTheLibraryWhatTheSystemSays() {
        val backend = FakeBackend()
        Connectivity.backend = backend
        load()
        val callback = shadowOf(manager).networkCallbacks.single()

        callback.onLinkPropertiesChanged(ShadowNetwork.newInstance(1), linkProperties("192.0.2.7"))

        assertEquals(1, backend.told)
    }
}
