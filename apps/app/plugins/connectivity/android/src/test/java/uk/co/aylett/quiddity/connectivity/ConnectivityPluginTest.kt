package uk.co.aylett.quiddity.connectivity

import android.app.Activity
import android.net.ConnectivityManager
import android.webkit.WebView
import androidx.test.core.app.ApplicationProvider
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
