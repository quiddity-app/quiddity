package uk.co.aylett.quiddity.contacts

import android.accounts.Account
import android.accounts.AccountManager
import android.app.Application
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.provider.ContactsContract
import android.provider.ContactsContract.CommonDataKinds.Event
import android.provider.ContactsContract.CommonDataKinds.Organization
import android.provider.ContactsContract.CommonDataKinds.Phone
import android.provider.ContactsContract.CommonDataKinds.Photo
import android.provider.ContactsContract.CommonDataKinds.StructuredName
import android.provider.ContactsContract.CommonDataKinds.Website
import android.provider.ContactsContract.Data
import android.provider.ContactsContract.RawContacts
import android.provider.ContactsContract.Settings
import androidx.test.core.app.ApplicationProvider
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PhoneBookTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val resolver = app.contentResolver
    private val book = PhoneBook(app)
    private lateinit var system: SystemContacts

    private val jane = contact(
        "jane",
        "Jane Doe",
        Triple("phone", "mobile", "07700 900123"),
        Triple("phone", null, "0131 496 0000"),
    )

    @Before
    fun giveThePhoneContacts() {
        system = Robolectric.setupContentProvider(SystemContacts::class.java, ContactsContract.AUTHORITY)
    }

    /** Hands over a new contact, and gives the row it is in. */
    private fun put(contact: JSONObject): String {
        book.put(null, contact)
        val held = book.held().let { rows -> List(rows.length()) { rows.getJSONObject(it) } }
        return held.single { it.getJSONObject("contact").getString("id") == contact.getString("id") }.getString("row")
    }

    /** The raw contact a row is, whatever has become of it since. */
    private fun raw(row: String) = row.substringBefore(':')

    // What the user does, in a contacts app: none of it as a sync adapter.

    private fun add(row: String, mimeType: String, vararg values: Pair<String, Any>) {
        val data = ContentValues().apply {
            put(Data.RAW_CONTACT_ID, raw(row).toLong())
            put(Data.MIMETYPE, mimeType)
            for ((column, value) in values) {
                if (value is ByteArray) put(column, value) else put(column, value.toString())
            }
        }
        resolver.insert(Data.CONTENT_URI, data)
    }

    private fun addPhoto(row: String) = add(row, Photo.CONTENT_ITEM_TYPE, Photo.PHOTO to byteArrayOf(1, 2, 3))

    private fun changeNumber(from: String, to: String) {
        val changed = resolver.update(
            Data.CONTENT_URI,
            ContentValues().apply { put(Phone.NUMBER, to) },
            "${Data.MIMETYPE}=? AND ${Phone.NUMBER}=?",
            arrayOf(Phone.CONTENT_ITEM_TYPE, from),
        )
        assertEquals(1, changed)
    }

    private fun make(accountType: String): String {
        val account = ContentValues().apply {
            put(RawContacts.ACCOUNT_NAME, PhoneBook.ACCOUNT_NAME)
            put(RawContacts.ACCOUNT_TYPE, accountType)
        }
        return ContentUris.parseId(resolver.insert(RawContacts.CONTENT_URI, account)!!).toString()
    }

    private fun delete(row: String) = resolver.delete(RawContacts.CONTENT_URI, "${RawContacts._ID}=?", arrayOf(raw(row)))

    // What is on the phone.

    private fun edited(): List<JSONObject> = book.edited().let { rows -> List(rows.length()) { rows.getJSONObject(it) } }

    /** Each row of one kind of data, as the values of [columns]. */
    private fun data(mimeType: String, vararg columns: String): List<List<String?>> =
        resolver.query(Data.CONTENT_URI, columns, "${Data.MIMETYPE}=?", arrayOf(mimeType), Data._ID)!!.use {
            buildList { while (it.moveToNext()) add(columns.indices.map(it::getString)) }
        }

    @Test
    fun whatIsPutIsHeldAndIsNoEdit() {
        val row = put(jane)

        assertEquals(listOf(mapOf("row" to row, "contact" to plain(jane))), plain(book.held()))
        assertEquals(emptyList<JSONObject>(), edited())
    }

    /**
     * Everything the graph can say of a contact comes back as it went. A photo
     * marks it edited without changing any of it, so a difference here is an
     * edit the user never made, written to their graph.
     */
    @Test
    fun aContactIsReadAsItWasPut() {
        val everything = contact(
            "jane",
            "Jane Doe",
            Triple("phone", "mobile", "07700 900123"),
            Triple("phone", "ski lodge", "0131 496 0000"),
            Triple("email", "work", "jane@example.com"),
            Triple("address", "home", "1 High Street\nEdinburgh"),
            Triple("nickname", null, "JD"),
            Triple("website", null, "https://example.com"),
            Triple("note", null, "Met at the lodge"),
            Triple("birthday", null, "1980-03-01"),
            Triple("organisation", null, "Acme"),
            Triple("job-title", null, "Engineer"),
        )
        val row = put(everything)
        addPhoto(row)

        val edit = edited().single()

        assertEquals(plain(everything), plain(edit.get("contact")))
        assertEquals(plain(everything), plain(edit.get("base")))
    }

    /** The two versions a merge needs: what the graph handed over, and what the user made of it. */
    @Test
    fun anEditComesWithWhatItWasMadeTo() {
        val row = put(jane)
        changeNumber("07700 900123", "07700 900456")

        val edit = edited().single()

        assertEquals(raw(row), raw(edit.getString("row")))
        assertEquals("jane", edit.getString("id"))
        assertFalse(edit.getBoolean("deleted"))
        assertEquals(plain(jane), plain(edit.get("base")))
        val now = contact(
            "jane",
            "Jane Doe",
            Triple("phone", "mobile", "07700 900456"),
            Triple("phone", null, "0131 496 0000"),
        )
        assertEquals(plain(now), plain(edit.get("contact")))
    }

    @Test
    fun puttingTheMergeBackReplacesTheContactAndSettlesTheEdit() {
        val row = put(jane)
        val other = put(contact("john", "John Roe", Triple("phone", null, "0141 496 0000")))
        changeNumber("07700 900123", "07700 900456")
        addPhoto(row)
        val merged = contact("jane", "Jane Smith", Triple("phone", "work", "07700 900456"))

        book.put(edited().single().getString("row"), merged)

        assertEquals(emptyList<JSONObject>(), edited())
        assertEquals(plain(merged), plain(book.held().getJSONObject(0).get("contact")))
        // The row the phone edited keeps the label it has there.
        assertEquals(
            listOf(
                listOf(raw(row), "07700 900456", Phone.TYPE_MOBILE.toString()),
                listOf(raw(other), "0141 496 0000", Phone.TYPE_OTHER.toString()),
            ),
            data(Phone.CONTENT_ITEM_TYPE, Data.RAW_CONTACT_ID, Phone.NUMBER, Phone.TYPE),
        )
        assertEquals("what the graph can't hold stays", 1, data(Photo.CONTENT_ITEM_TYPE, Data._ID).size)
    }

    /** A contact made on the phone, with what the graph may have nowhere for. */
    private fun arrival(): String {
        val row = make(PhoneBook.ACCOUNT_TYPE)
        add(row, StructuredName.CONTENT_ITEM_TYPE, StructuredName.DISPLAY_NAME to "Jane Doe")
        add(row, Phone.CONTENT_ITEM_TYPE, Phone.NUMBER to "07700 900123", Phone.TYPE to Phone.TYPE_CAR)
        add(row, Website.CONTENT_ITEM_TYPE, Website.URL to "https://example.com")
        add(
            row,
            Organization.CONTENT_ITEM_TYPE,
            Organization.COMPANY to "Acme",
            Organization.DEPARTMENT to "Platform",
        )
        return row
    }

    private fun numbers() = data(Phone.CONTENT_ITEM_TYPE, Phone.NUMBER, Phone.TYPE)

    private fun websites() = data(Website.CONTENT_ITEM_TYPE, Website.URL)

    private fun organisations() =
        data(Organization.CONTENT_ITEM_TYPE, Organization.COMPANY, Organization.DEPARTMENT)

    @Test
    fun puttingTakesOffNothingThatWasNotHandedOver() {
        arrival()
        // The graph kept the number, under no label, and the company.
        val taken = contact(
            "jane",
            "Jane Doe",
            Triple("phone", null, "07700 900123"),
            Triple("organisation", null, "Acme"),
        )

        book.put(edited().single().getString("row"), taken)

        assertEquals(listOf(listOf("07700 900123", Phone.TYPE_CAR.toString())), numbers())
        assertEquals(listOf(listOf<String?>("https://example.com")), websites())
        assertEquals(listOf(listOf<String?>("Acme", "Platform")), organisations())
        assertEquals(emptyList<JSONObject>(), edited())
    }

    @Test
    fun whatWasHandedOverIsReplacedAndTheRestStays() {
        arrival()
        book.put(
            edited().single().getString("row"),
            contact(
                "jane",
                "Jane Doe",
                Triple("phone", null, "07700 900123"),
                Triple("organisation", null, "Acme"),
            ),
        )

        val moved = contact(
            "jane",
            "Jane Doe",
            Triple("phone", null, "07700 900456"),
            Triple("organisation", null, "Initech"),
        )
        book.put(book.held().getJSONObject(0).getString("row"), moved)

        assertEquals(listOf(listOf("07700 900456", Phone.TYPE_OTHER.toString())), numbers())
        assertEquals(listOf(listOf<String?>("https://example.com")), websites())
        assertEquals(listOf(listOf<String?>("Initech", "Platform")), organisations())
    }

    @Test
    fun aHeldContactWaitsUntilItIsEdited() {
        val row = arrival()

        book.hold(edited().single().getString("row"))

        assertEquals(emptyList<JSONObject>(), edited())
        assertEquals(0, book.held().length())
        assertEquals(raw(row), raw(book.waiting().getJSONObject(0).getString("row")))
        add(row, Website.CONTENT_ITEM_TYPE, Website.URL to "https://example.org")
        assertEquals(1, edited().size)
        assertEquals(0, book.waiting().length())
    }

    @Test
    fun mergingMovesWhatOnlyTheOtherHasAndDeletesIt() {
        put(jane)
        arrival()
        addPhoto(raw(edited().single().getString("row")))
        book.put(edited().single().getString("row"), jane)
        val rows = book.held()
        val (kept, surplus) = List(2) { rows.getJSONObject(it).getString("row") }

        book.merge(surplus, kept)

        assertEquals(1, book.held().length())
        assertEquals(listOf(listOf<String?>("https://example.com")), websites())
        assertEquals(1, data(Photo.CONTENT_ITEM_TYPE, Data._ID).size)
        assertEquals(2, numbers().size)
    }

    @Test
    fun mergingKeepsTheFullerAccountOfOneJob() {
        val acme = contact("jane", "Jane Doe", Triple("organisation", null, "Acme"))
        put(acme)
        // Made on the phone with the department, which was never handed over.
        arrival()
        book.put(edited().single().getString("row"), acme)
        val rows = book.held()
        val (kept, surplus) = List(2) { rows.getJSONObject(it).getString("row") }

        book.merge(surplus, kept)

        assertEquals(listOf(listOf<String?>("Acme", "Platform")), organisations())
    }

    @Test
    fun aReleasedContactKeepsWhatIsOnlyOnThePhone() {
        arrival()

        book.release(edited().single().getString("row"))

        assertEquals(1, numbers().size)
        assertEquals(1, websites().size)
        assertEquals("not held, and no edit", 0, book.held().length())
        assertEquals(emptyList<JSONObject>(), edited())
    }

    /** Its page may be another contact now, or in another graph's way. */
    @Test
    fun whatIsLeftOfAReleasedContactIsNoLongerThePages() {
        val row = put(jane)
        addPhoto(row)

        book.release(edited().single().getString("row"))
        addWebsite(row)
        assertEquals(emptyList<JSONObject>(), edited())

        delete(row)
        assertTrue(edited().single().isNull("id"))
    }

    private fun addWebsite(row: String) =
        add(row, Website.CONTENT_ITEM_TYPE, Website.URL to "https://example.org")

    @Test
    fun oneHandedOverEntryAccountsForOneRow() {
        val once = contact("jane", "Jane Doe", Triple("phone", null, "111"))
        val row = put(once)
        add(row, Phone.CONTENT_ITEM_TYPE, Phone.NUMBER to "111", Phone.TYPE to Phone.TYPE_OTHER)
        val read = edited().single().getString("row")

        book.put(read, once)
        assertEquals(2, numbers().size)

        book.release(book.held().getJSONObject(0).getString("row"))
        assertEquals(1, numbers().size)
    }

    @Test
    fun aReleasedContactWithNothingElseIsDeleted() {
        val row = put(jane)

        book.release(row)

        assertEquals(emptyList<List<String?>>(), numbers())
        assertEquals(0, book.held().length())
        assertThrows(Exception::class.java) { book.release(row) }
    }

    @Test
    fun aContactMadeOnThePhoneIsNobodysUntilItIsPut() {
        val row = make(PhoneBook.ACCOUNT_TYPE)
        add(row, StructuredName.CONTENT_ITEM_TYPE, StructuredName.DISPLAY_NAME to "Jane Doe")

        val made = edited().single()

        assertTrue(made.isNull("id"))
        assertTrue(made.isNull("base"))
        assertEquals(plain(contact("", "Jane Doe")), plain(made.get("contact")))
        assertEquals("it was never handed over", 0, book.held().length())

        book.put(made.getString("row"), contact("new", "Jane Doe"))
        addPhoto(row)
        assertEquals("new", edited().single().getString("id"))
    }

    @Test
    fun aContactDeletedOnThePhoneIsAnEditUntilItIsRemoved() {
        val row = put(jane)
        delete(row)

        val gone = edited().single()

        assertTrue(gone.getBoolean("deleted"))
        assertEquals("jane", gone.getString("id"))
        assertEquals(plain(jane), plain(gone.get("base")))
        assertEquals(plain(contact("jane", "")), plain(gone.get("contact")))

        book.remove(gone.getString("row"))
        assertEquals(emptyList<JSONObject>(), edited())
    }

    /** The graph's side of the contact changed too, and it is kept. */
    @Test
    fun puttingADeletedContactBringsItBack() {
        val row = put(jane)
        delete(row)

        book.put(edited().single().getString("row"), jane)

        assertEquals(emptyList<JSONObject>(), edited())
        assertEquals(1, book.held().length())
    }

    @Test
    fun removingAContactLeavesTheOthers() {
        val row = put(jane)
        val other = put(contact("john", "John Roe"))

        book.remove(row)

        assertEquals(other, book.held().getJSONObject(0).getString("row"))
        assertEquals(1, book.held().length())
        assertEquals("removed for good, not for us to hear of", emptyList<JSONObject>(), edited())
    }

    /** Made after the contacts were read, which nothing would hear of again if it were written over. */
    @Test
    fun anEditThatHasNotBeenReadIsNotWrittenOver() {
        put(jane)
        changeNumber("07700 900123", "07700 900456")
        val read = edited().single().getString("row")
        changeNumber("07700 900456", "07700 900789")

        assertThrows(Exception::class.java) { book.put(read, jane) }
        assertThrows(Exception::class.java) { book.remove(read) }

        val now = edited().single().getJSONObject("contact").getJSONArray("entries").getJSONObject(0)
        assertEquals("07700 900789", now.getString("value"))
    }

    /** Between the edits being asked for and the rest: its row would be put to as if it had none. */
    @Test
    fun aContactWithAnEditIsNotHeldAsItWasPut() {
        put(jane)
        changeNumber("07700 900123", "07700 900456")

        assertThrows(IllegalStateException::class.java) { book.held() }
    }

    /** Left out, it would be missing from the phone, and so made again. */
    @Test
    fun aContactDeletedSinceTheEditsWereReadIsNotJustMissing() {
        val row = put(jane)
        put(contact("john", "John Roe"))
        assertEquals(emptyList<JSONObject>(), edited())
        delete(row)

        assertThrows(IllegalStateException::class.java) { book.held() }
        book.remove(edited().single().getString("row"))
        assertEquals(1, book.held().length())
    }

    /** Empty would be the user having deleted everything. */
    @Test
    fun contactsThatCannotBeReadAreNotEmpty() {
        addPhoto(put(jane))
        system.crashed = true

        assertThrows(IllegalStateException::class.java) { book.edited() }
        assertThrows(IllegalStateException::class.java) { book.held() }
    }

    @Test
    fun onlyTheBirthdayIsReplacedOfAContactsDates() {
        val row = put(contact("jane", "Jane Doe", Triple("birthday", null, "1980-03-01")))
        add(row, Event.CONTENT_ITEM_TYPE, Event.START_DATE to "2010-06-05", Event.TYPE to Event.TYPE_ANNIVERSARY)

        val merged = contact("jane", "Jane Doe", Triple("birthday", null, "1980-03-02"))
        book.put(edited().single().getString("row"), merged)

        assertEquals(
            listOf(
                listOf("2010-06-05", Event.TYPE_ANNIVERSARY.toString()),
                listOf("1980-03-02", Event.TYPE_BIRTHDAY.toString()),
            ),
            data(Event.CONTENT_ITEM_TYPE, Event.START_DATE, Event.TYPE),
        )
    }

    @Test
    fun anotherAccountsContactsAreNotOurs() {
        make("com.example")

        assertEquals(emptyList<JSONObject>(), edited())
    }

    @Test
    fun companiesAndTitlesArePairedInOrder() {
        book.put(
            null,
            contact(
                "jane",
                "Jane Doe",
                Triple("organisation", null, "Acme"),
                Triple("organisation", null, "Globex"),
                Triple("job-title", null, "Engineer"),
            ),
        )

        assertEquals(
            listOf(listOf("Acme", "Engineer"), listOf("Globex", null)),
            data(Organization.CONTENT_ITEM_TYPE, Organization.COMPANY, Organization.TITLE),
        )
    }

    @Test
    fun whatTheGraphHasNoFieldForIsNotRead() {
        val row = put(jane)
        add(row, Event.CONTENT_ITEM_TYPE, Event.START_DATE to "2010-06-05", Event.TYPE to Event.TYPE_ANNIVERSARY)
        add(row, Phone.CONTENT_ITEM_TYPE, Phone.NUMBER to " ", Phone.TYPE to Phone.TYPE_HOME)

        assertEquals(plain(jane), plain(edited().single().get("contact")))
    }

    /** Better an edit with nothing to merge against than every contact unreadable. */
    @Test
    fun aDamagedRecordOfWhatWasPutIsAsIfThereWereNone() {
        val row = put(jane)
        val damaged = ContentValues().apply { put(RawContacts.SYNC1, "{") }
        resolver.update(RawContacts.CONTENT_URI, damaged, "${RawContacts._ID}=?", arrayOf(raw(row)))

        assertTrue(edited().single().isNull("base"))
        assertEquals(0, book.held().length())
    }

    @Test
    fun turningContactsOnMakesAnAccountWhoseContactsShow() {
        val account = Account(PhoneBook.ACCOUNT_NAME, PhoneBook.ACCOUNT_TYPE)
        assertFalse(book.enabled())

        // Again, as after the account was removed in the system's settings.
        repeat(2) { book.enable() }

        assertTrue(book.enabled())
        assertEquals(listOf(account), AccountManager.get(app).accounts.toList())
        assertEquals("or they can't be edited", 1, ContentResolver.getIsSyncable(account, ContactsContract.AUTHORITY))
        val shown = resolver.query(Settings.CONTENT_URI, arrayOf(Settings.UNGROUPED_VISIBLE), null, null, null)!!
        shown.use {
            assertEquals(1, it.count)
            it.moveToFirst()
            assertEquals(1, it.getInt(0))
        }

        book.disable()
        assertFalse(book.enabled())
    }
}
