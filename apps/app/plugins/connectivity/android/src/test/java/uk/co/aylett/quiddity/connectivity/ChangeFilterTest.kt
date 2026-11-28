package uk.co.aylett.quiddity.connectivity

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChangeFilterTest {
    private val wifi = setOf(1)
    private val cellular = setOf(0)
    private val home = setOf("192.0.2.7", "2001:db8::7")

    @Test
    fun saysNothingUntilTheNetworkHasAnAddress() {
        val filter = ChangeFilter()

        assertFalse(filter.available(1))
        assertFalse(filter.capabilities(1, validated = false, transports = wifi))
        assertFalse(filter.addresses(1, emptySet()))
    }

    @Test
    fun reportsOnceTheNetworkHasAnAddressAndNotAgainForTheSame() {
        val filter = ChangeFilter()
        filter.available(1)

        assertTrue(filter.addresses(1, home))
        assertFalse("the same again", filter.addresses(1, home))
        assertFalse("and a repeat of the others", filter.available(1))
    }

    @Test
    fun reportsWhenTheAddressesChange() {
        val filter = ChangeFilter()
        filter.addresses(1, home)

        assertTrue(filter.addresses(1, setOf("192.0.2.8")))
    }

    @Test
    fun reportsWhenTheInternetIsFoundPastTheNetwork() {
        val filter = ChangeFilter()
        filter.addresses(1, home)

        assertTrue("a captive portal, say, is past", filter.capabilities(1, validated = true, transports = emptySet()))
        assertFalse(filter.capabilities(1, validated = true, transports = emptySet()))
    }

    @Test
    fun reportsWhenTheKindOfNetworkChanges() {
        val filter = ChangeFilter()
        filter.addresses(1, home)
        filter.capabilities(1, validated = true, transports = wifi)

        assertTrue(filter.capabilities(1, validated = true, transports = cellular))
    }

    @Test
    fun aNewNetworkIsReportedOnlyOnceItHasAddressesOfItsOwn() {
        val filter = ChangeFilter()
        filter.addresses(1, home)

        assertFalse("wifi to mobile data starts with no addresses", filter.available(2))
        assertTrue(filter.addresses(2, home))
    }

    @Test
    fun anEventForANetworkItHasNotHeardOfIsTakenAsItBeingTheDefault() {
        val filter = ChangeFilter()
        filter.addresses(1, home)

        assertTrue(filter.addresses(2, home))
    }

    @Test
    fun aNetworkThatReturnsAfterBeingLostIsReported() {
        val filter = ChangeFilter()
        filter.addresses(1, home)

        filter.lost(1)
        assertFalse("nothing to bind to while it is gone", filter.available(1))
        assertTrue(filter.addresses(1, home))
    }

    @Test
    fun aNetworkThatIsNotTheDefaultGoingIsNothingToIt() {
        val filter = ChangeFilter()
        filter.addresses(2, home)

        filter.lost(1)

        assertFalse(filter.addresses(2, home))
    }
}
