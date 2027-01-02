package uk.co.aylett.quiddity.connectivity

import org.junit.Assert.assertEquals
import org.junit.Test

class LocalNetworkTest {
    @Test
    fun anOlderSystemNeedsNoPermissionWhateverIsSaidOfIt() {
        for (said in listOf(null, "denied", "prompt")) {
            assertEquals(LocalNetwork.State.Unneeded, LocalNetwork.state(36, said))
        }
    }

    @Test
    fun android17IsAskedAfter() {
        val states = mapOf(
            "granted" to LocalNetwork.State.Allowed,
            "denied" to LocalNetwork.State.Refused,
            "prompt" to LocalNetwork.State.Askable,
            "prompt-with-rationale" to LocalNetwork.State.Askable,
        )
        for ((said, state) in states) {
            assertEquals(state, LocalNetwork.state(37, said))
        }
    }

    @Test
    fun onlyAnAllowedOrUnneededOneIsUsed() {
        assertEquals(
            listOf(LocalNetwork.State.Unneeded, LocalNetwork.State.Allowed),
            LocalNetwork.State.entries.filter { LocalNetwork.usable(it) },
        )
    }
}
