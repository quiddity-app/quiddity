package uk.co.aylett.quiddity.back

import android.os.Bundle
import android.webkit.WebView
import androidx.appcompat.app.AppCompatActivity
import app.tauri.plugin.PluginManager
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

open class Themed : AppCompatActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(androidx.appcompat.R.style.Theme_AppCompat)
        super.onCreate(savedInstanceState)
    }
}

class Page : Themed()

class Other : Themed()

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BackPluginTest {
    private inline fun <reified A : Themed> open(): A = Robolectric.buildActivity(A::class.java).setup().get()

    /** A webview with a page to go back to, which Tauri is told of. */
    private fun webView(activity: Themed) = WebView(activity).also {
        shadowOf(it).pushEntryToHistory("http://tauri.localhost/")
        shadowOf(it).pushEntryToHistory("http://tauri.localhost/all/")
        PluginManager.onWebViewCreated(it)
    }

    @Test
    fun anActivityMadeAgainHearsTheBackGesture() {
        val controller = Robolectric.buildActivity(Page::class.java).setup()
        val first = controller.get()
        BackPlugin(first)

        // What Android does for a change of font size, and in the same process.
        val again = controller.recreate().get()
        assertNotSame(first, again)
        assertFalse("nothing to go back to yet", again.onBackPressedDispatcher.hasEnabledCallbacks())
        val webView = webView(again)
        assertTrue(again.onBackPressedDispatcher.hasEnabledCallbacks())

        again.onBackPressedDispatcher.onBackPressed()
        assertEquals("http://tauri.localhost/", webView.url)
        assertFalse(again.isFinishing)
    }

    @Test
    fun anActivityOfAnotherKindDoesNotTakeThePagesPlace() {
        BackPlugin(open<Page>())
        val page = open<Page>()

        val other = open<Other>()
        webView(page)

        assertTrue(page.onBackPressedDispatcher.hasEnabledCallbacks())
        assertFalse(other.onBackPressedDispatcher.hasEnabledCallbacks())
    }
}
