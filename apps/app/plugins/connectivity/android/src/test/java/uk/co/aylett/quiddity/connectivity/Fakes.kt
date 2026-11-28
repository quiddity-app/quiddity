package uk.co.aylett.quiddity.connectivity

import android.net.LinkAddress
import android.net.LinkProperties
import java.net.InetAddress
import org.junit.rules.TestWatcher
import org.junit.runner.Description

/** What a test says the library does: it counts being told. */
class FakeBackend(var failure: Throwable? = null) : ConnectivityBackend {
    var told = 0

    override fun networkChanged() {
        failure?.let { throw it }
        told += 1
    }
}

/** Puts [Connectivity] back as it was, so that a test that started it leaves nothing behind. */
class ConnectivityRule : TestWatcher() {
    private val backend = Connectivity.backend

    override fun finished(description: Description?) {
        Connectivity.stop()
        Connectivity.backend = backend
    }
}

/**
 * Link properties with [addresses], as the system would report them. A
 * `LinkAddress` can't be made, nor one added, through the SDK the tests compile
 * against (both are hidden), but the framework Robolectric runs has them, so
 * this reaches them by reflection.
 */
fun linkProperties(vararg addresses: String): LinkProperties {
    val properties = LinkProperties()
    val make = LinkAddress::class.java.getConstructor(InetAddress::class.java, Int::class.javaPrimitiveType)
    val add = LinkProperties::class.java.getMethod("addLinkAddress", LinkAddress::class.java)
    for (address in addresses) {
        add.invoke(properties, make.newInstance(InetAddress.getByName(address), 24))
    }
    return properties
}
