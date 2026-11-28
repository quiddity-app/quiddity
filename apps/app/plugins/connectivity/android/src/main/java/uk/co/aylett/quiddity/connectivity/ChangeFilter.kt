package uk.co.aylett.quiddity.connectivity

/**
 * Decides when what Android says about the default network is a change the
 * library should hear of, with no Android in it.
 *
 * The system says a network is available before it says what addresses it has,
 * and then says more about it each time something about it moves (its signal,
 * its addresses, whether the internet is found to be past it). The library
 * rebinds its endpoint when told, so what it needs is one word when the network
 * has become one it can use or a different one, and not one for each thing the
 * system said on the way. So this keeps what the default network is, and says
 * a change is due when that is something it has not yet reported, and has an
 * address to bind to.
 */
class ChangeFilter {
    /** What a network is, as far as the library can tell it apart. */
    private data class Snapshot(
        val network: Long,
        val validated: Boolean,
        val transports: Set<Int>,
        val addresses: Set<String>,
    )

    private var network: Long? = null
    private var validated = false
    private var transports: Set<Int> = emptySet()
    private var addresses: Set<String> = emptySet()
    private var reported: Snapshot? = null

    /** [network] is the default network now. Returns whether to report. */
    @Synchronized
    fun available(network: Long): Boolean {
        switchTo(network)
        return due()
    }

    /** What [network] can do: [validated] is the system finding the internet past it. */
    @Synchronized
    fun capabilities(network: Long, validated: Boolean, transports: Set<Int>): Boolean {
        switchTo(network)
        this.validated = validated
        this.transports = transports
        return due()
    }

    /** The addresses [network] has. */
    @Synchronized
    fun addresses(network: Long, addresses: Set<String>): Boolean {
        switchTo(network)
        this.addresses = addresses
        return due()
    }

    /**
     * [network] has gone. A network that isn't the default one going is nothing
     * to this. After the default one goes there is nothing to report, and the
     * next network is reported even if it is the one that went, since the library
     * will have lost what it had bound to.
     */
    @Synchronized
    fun lost(network: Long) {
        if (this.network != network) return
        this.network = null
        validated = false
        transports = emptySet()
        addresses = emptySet()
        reported = null
    }

    private fun switchTo(network: Long) {
        if (this.network == network) return
        this.network = network
        validated = false
        transports = emptySet()
        addresses = emptySet()
    }

    private fun due(): Boolean {
        val now = Snapshot(network ?: return false, validated, transports, addresses)
        // A network with no address is nothing to bind to yet: wait for them.
        if (now.addresses.isEmpty() || now == reported) return false
        reported = now
        return true
    }
}
