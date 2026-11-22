package uk.co.aylett.quiddity.contacts

import android.provider.ContactsContract.CommonDataKinds.Phone
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class KindsTest {
    private val all = listOf(Kinds.phones, Kinds.emails, Kinds.addresses)

    private fun Kinds.thereAndBack(label: String?): String? = kindOf(label).let { (kind, custom) -> labelOf(kind, custom) }

    /** Otherwise the graph would take the phone to have edited what it was only given. */
    @Test
    fun aLabelComesBackAsItWent() {
        for (kinds in all) {
            for (label in listOf(null, "home", "work", "mobile", "work fax", "Ski lodge")) {
                assertEquals(label, kinds.thereAndBack(label))
            }
        }
    }

    @Test
    fun aLabelTheContactsAppOffersIsItsOwnKind() {
        assertEquals(Pair(Phone.TYPE_MOBILE, null), Kinds.phones.kindOf(" Mobile "))
        assertEquals(Pair(Kinds.CUSTOM, "Ski lodge"), Kinds.phones.kindOf(" Ski lodge "))
    }

    @Test
    fun otherIsNoLabel() {
        for (kinds in all) {
            assertNull(kinds.thereAndBack("Other"))
            assertNull(kinds.thereAndBack(" "))
        }
    }

    /** What the user chose in the contacts app and the graph has no name for. */
    @Test
    fun aKindOnlyThePhoneOffersIsReadWhereItHasAName() {
        assertEquals("work fax", Kinds.phones.labelOf(Phone.TYPE_FAX_WORK, null))
        assertNull(Kinds.phones.labelOf(Phone.TYPE_TELEX, null))
        assertNull(Kinds.phones.labelOf(Kinds.CUSTOM, " "))
    }
}
