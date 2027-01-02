package uk.co.aylett.quiddity.sync

import android.content.Context
import android.content.ContextWrapper
import org.junit.rules.TestWatcher
import org.junit.runner.Description

/** What a test says the library does, and what it was asked. */
class FakeBackend(
    var outcome: Int = Outcome.SETTLED,
    var isOutstanding: () -> Boolean = { false },
    var failure: Throwable? = null,
    var during: () -> Unit = {},
) : SyncBackend {
    data class Call(
        val dataDir: String,
        val identifier: String,
        val timeoutSecs: Int,
        val blobs: Boolean,
        val localNetwork: Boolean,
    )

    val calls = mutableListOf<Call>()

    override fun syncOnce(
        dataDir: String,
        identifier: String,
        timeoutSecs: Int,
        blobs: Boolean,
        localNetwork: Boolean,
    ): Int {
        failure?.let { throw it }
        during()
        calls += Call(dataDir, identifier, timeoutSecs, blobs, localNetwork)
        return outcome
    }

    override fun outstanding(): Boolean {
        failure?.let { throw it }
        return isOutstanding()
    }
}

/** Puts [Sync] back as it was, so that a test that replaced it leaves nothing behind. */
class SyncRule : TestWatcher() {
    private val backend = Sync.backend
    private val metered = Sync.metered

    override fun finished(description: Description?) {
        Sync.backend = backend
        Sync.metered = metered
    }
}

/** Waits for something another thread does, for up to five seconds. */
fun waitUntil(what: String, condition: () -> Boolean) {
    val end = System.currentTimeMillis() + 5_000
    while (!condition()) {
        if (System.currentTimeMillis() > end) throw AssertionError("timed out waiting for $what")
        Thread.sleep(20)
    }
}

/**
 * A context whose wifi service is missing ([Wifi.Missing]) or refuses a lock
 * ([Wifi.Refuses]), as a phone without wifi or one that has taken the
 * permission away would be.
 */
class WifiTroubleContext(base: Context, private val trouble: Wifi) : ContextWrapper(base) {
    enum class Wifi { Missing, Refuses }

    override fun getApplicationContext(): Context = this

    override fun getSystemService(name: String): Any? {
        if (name != Context.WIFI_SERVICE) return super.getSystemService(name)
        return when (trouble) {
            Wifi.Missing -> null
            Wifi.Refuses -> throw SecurityException("no multicast for you")
        }
    }
}
