package uk.co.aylett.quiddity.contacts

import android.accounts.AccountManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.xmlpull.v1.XmlPullParser

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ServicesTest {
    /** The contacts app lists the account, and lets its contacts be edited, only if both answer. */
    @Test
    fun theSystemCanReachBoth() {
        assertNotNull(Robolectric.setupService(AuthenticatorService::class.java).onBind(Intent()))
        assertNotNull(Robolectric.setupService(SyncService::class.java).onBind(Intent()))
    }

    /**
     * Without a schema the account is "view only". One that offers what isn't
     * taken back would lose what is typed into it.
     */
    @Test
    fun theSchemaOffersOnlyWhatIsTakenBack() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val service = context.packageManager.getServiceInfo(
            ComponentName(context, SyncService::class.java),
            PackageManager.GET_META_DATA,
        )
        val xml = checkNotNull(
            service.loadXmlMetaData(context.packageManager, "android.provider.CONTACTS_STRUCTURE"),
        ) { "no schema" }

        val offered = LinkedHashMap<String, MutableSet<String>>()
        var kind = ""
        while (xml.next() != XmlPullParser.END_DOCUMENT) {
            if (xml.eventType != XmlPullParser.START_TAG) continue
            if (xml.name == "DataKind") {
                kind = xml.getAttributeValue(null, "kind")
                offered[kind] = LinkedHashSet()
            } else if (xml.name == "Type") {
                offered.getValue(kind).add(xml.getAttributeValue(null, "type"))
            }
        }

        val labelled = setOf("mobile", "home", "work", "other", "custom")
        assertEquals(
            mapOf(
                "name" to emptySet(),
                // Required by the contacts app, and not taken back.
                "photo" to emptySet(),
                "phone" to labelled,
                "email" to labelled,
                // A `mobile` address would come back as a custom one.
                "postal" to labelled - "mobile",
                "organization" to emptySet(),
                "nickname" to emptySet(),
                "website" to emptySet(),
                "event" to setOf("birthday"),
                "note" to emptySet<String>(),
            ),
            offered,
        )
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
