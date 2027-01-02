package uk.co.aylett.quiddity.sync

import android.content.Context
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Build
import android.util.Log
import androidx.work.Worker
import androidx.work.WorkerParameters

/**
 * Syncs the graph once, for [SyncScheduler]'s periodic job. The system gives a
 * job about ten minutes at most, and this uses a couple. What counts as worth
 * trying again is [SyncPolicy.verdict]'s.
 */
class SyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val context = applicationContext
        // Files can be large: on a metered network only the graph is synced.
        val metered = Sync.metered(context)
        // A run has no window, so the connectivity plugin isn't there to hold the
        // lock that lets mDNS through: held for this run and no longer.
        val multicast = holdMulticast(context)
        val outcome = try {
            Sync.backend.syncOnce(
                context.dataDir.absolutePath,
                context.packageName,
                SyncPolicy.TIMEOUT_SECS,
                !metered,
                localNetworkAllowed(context),
            )
        } catch (e: UnsatisfiedLinkError) {
            Log.e(TAG, "the library has no sync call: ${e.message}")
            return Result.failure()
        } finally {
            multicast?.release()
        }
        Log.i(TAG, "synced: outcome $outcome${if (metered) " (metered, no files)" else ""}")
        return when (SyncPolicy.verdict(outcome, runAttemptCount)) {
            Verdict.RETRY -> Result.retry()
            Verdict.DONE -> Result.success()
        }
    }

    /** Only what the user has allowed in the app, since a run with no window can't ask. */
    private fun localNetworkAllowed(context: Context): Boolean =
        SyncPolicy.localNetwork(Build.VERSION.SDK_INT) {
            context.checkSelfPermission("android.permission.ACCESS_LOCAL_NETWORK") ==
                PackageManager.PERMISSION_GRANTED
        }

    /**
     * Android's wifi chip drops multicast packets unless an app holds this, and
     * mDNS (devices on the same network, found without a relay) is multicast.
     * Null if it can't be taken: the relay finds devices as it did.
     */
    private fun holdMulticast(context: Context): WifiManager.MulticastLock? =
        try {
            context.getSystemService(WifiManager::class.java)?.createMulticastLock("quiddity-sync")?.apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (e: RuntimeException) {
            Log.w(TAG, "Couldn't take the multicast lock", e)
            null
        }

    private companion object {
        const val TAG = "QuiddityBackgroundSync"
    }
}
