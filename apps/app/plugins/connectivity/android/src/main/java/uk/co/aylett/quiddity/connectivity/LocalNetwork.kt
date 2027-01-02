package uk.co.aylett.quiddity.connectivity

/**
 * Android 17 keeps an app that targets it off the local network until the user
 * allows it, in the "Nearby devices" group: without that, mDNS fails with
 * `EPERM` and so does every direct connection to a device on the same network.
 * Older systems have no such permission, and asking them after it would say it
 * is refused.
 */
object LocalNetwork {
    /** `Manifest.permission.ACCESS_LOCAL_NETWORK`, which the SDK this compiles against lacks. */
    const val PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"

    /** The first release that has it: Android 17. */
    private const val SINCE = 37

    /** The names `connectivity`'s `LocalNetwork` reads in Rust. */
    enum class State(val wire: String) {
        /** The system has no such permission. */
        Unneeded("unneeded"),
        Allowed("allowed"),

        /** The system will show its dialog if asked. */
        Askable("askable"),

        /** Refused for good: only the system's settings can change it. */
        Refused("refused"),
    }

    /**
     * How it stands on release [sdk], where [permission] is Tauri's word for
     * the permission (`granted`, `denied`, `prompt`, `prompt-with-rationale`).
     */
    fun state(sdk: Int, permission: String?): State =
        when {
            sdk < SINCE -> State.Unneeded
            permission == "granted" -> State.Allowed
            permission == "denied" -> State.Refused
            else -> State.Askable
        }

    /** Whether the app may use the local network. */
    fun usable(state: State): Boolean = state == State.Unneeded || state == State.Allowed
}
