package uk.co.aylett.quiddity.contacts

import android.accounts.AccountManager
import android.content.Intent
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ServicesTest {
    /** The contacts app lists the account, and lets its contacts be edited, only if both answer. */
    @Test
    fun theSystemCanReachBoth() {
        assertNotNull(Robolectric.setupService(AuthenticatorService::class.java).onBind(Intent()))
        assertNotNull(Robolectric.setupService(SyncService::class.java).onBind(Intent()))
    }

    /** Only the app makes one, since it is what turning contacts on is. */
    @Test
    fun anAccountCannotBeAddedInTheSystemsSettings() {
        val authenticator = Authenticator(ApplicationProvider.getApplicationContext())

        val answer = authenticator.addAccount(null, PhoneBook.ACCOUNT_TYPE, null, null, null)

        assertEquals(
            AccountManager.ERROR_CODE_UNSUPPORTED_OPERATION,
            answer.getInt(AccountManager.KEY_ERROR_CODE),
        )
        assertFalse(answer.containsKey(AccountManager.KEY_ACCOUNT_NAME))
    }
}
