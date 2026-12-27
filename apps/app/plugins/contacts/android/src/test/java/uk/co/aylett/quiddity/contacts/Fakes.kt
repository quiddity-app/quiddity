package uk.co.aylett.quiddity.contacts

import android.content.ContentProvider
import android.content.ContentProviderOperation
import android.content.ContentProviderResult
import android.content.ContentUris
import android.content.ContentValues
import android.database.Cursor
import android.database.sqlite.SQLiteDatabase
import android.net.Uri
import android.provider.ContactsContract
import android.provider.ContactsContract.Data
import android.provider.ContactsContract.RawContacts
import android.provider.ContactsContract.Settings
import org.json.JSONArray
import org.json.JSONObject

/**
 * The system's contacts, which Robolectric doesn't have: the provider is an
 * app of Android's own. This is as much of it as [PhoneBook] relies on: the
 * tables, and what a write means. A write by a sync adapter is taken as it is.
 * Anyone else's is the user's, so it marks the contact dirty, and a delete only
 * flags it. Any write gives the contact another version. It says nothing about what the real one does beyond that, such as
 * splitting a name into its parts.
 */
class SystemContacts : ContentProvider() {
    private lateinit var db: SQLiteDatabase

    /** Whether it has crashed, which its callers are told by getting no cursor. */
    var crashed = false

    override fun onCreate(): Boolean {
        db = SQLiteDatabase.create(null)
        db.execSQL(
            "CREATE TABLE raw_contacts (_id INTEGER PRIMARY KEY AUTOINCREMENT, account_name TEXT, " +
                "account_type TEXT, sourceid TEXT, sync1 TEXT, sync2 TEXT, dirty INTEGER NOT NULL DEFAULT 0, " +
                "deleted INTEGER NOT NULL DEFAULT 0, version INTEGER NOT NULL DEFAULT 1)",
        )
        db.execSQL(
            "CREATE TABLE data (_id INTEGER PRIMARY KEY AUTOINCREMENT, raw_contact_id INTEGER NOT NULL, " +
                "mimetype TEXT NOT NULL, data1 TEXT, data2 TEXT, data3 TEXT, data4 TEXT, data5 TEXT, " +
                "data6 TEXT, data7 TEXT, data8 TEXT, data9 TEXT, data10 TEXT, data11 TEXT, data12 TEXT, " +
                "data13 TEXT, data14 TEXT, data15 BLOB)",
        )
        db.execSQL(
            "CREATE TABLE settings (account_name TEXT, account_type TEXT, ungrouped_visible INTEGER, " +
                "should_sync INTEGER, UNIQUE (account_name, account_type))",
        )
        return true
    }

    /** All or nothing, as the system's is. */
    override fun applyBatch(operations: ArrayList<ContentProviderOperation>): Array<ContentProviderResult> {
        db.beginTransaction()
        try {
            return super.applyBatch(operations).also { db.setTransactionSuccessful() }
        } finally {
            db.endTransaction()
        }
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor? = if (crashed) null else db.query(table(uri), projection, selection, selectionArgs, null, null, sortOrder)

    override fun insert(uri: Uri, values: ContentValues?): Uri {
        val row = ContentValues(values)
        if (table(uri) == RAW_CONTACTS && !bySyncAdapter(uri)) row.put(RawContacts.DIRTY, 1)
        val id = db.insertOrThrow(table(uri), null, row)
        if (table(uri) == DATA) changed(uri, listOf(row.getAsLong(Data.RAW_CONTACT_ID)))
        return ContentUris.withAppendedId(uri, id)
    }

    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?): Int {
        changed(uri, contacts(uri, selection, selectionArgs))
        return db.update(table(uri), values, selection, selectionArgs)
    }

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int {
        val contacts = contacts(uri, selection, selectionArgs)
        changed(uri, contacts)
        if (table(uri) != RAW_CONTACTS) return db.delete(table(uri), selection, selectionArgs)
        for (id in contacts) {
            if (bySyncAdapter(uri)) {
                db.delete(DATA, "raw_contact_id=$id", null)
                db.delete(RAW_CONTACTS, "_id=$id", null)
            } else {
                db.execSQL("UPDATE raw_contacts SET deleted=1 WHERE _id=$id")
            }
        }
        return contacts.size
    }

    override fun getType(uri: Uri): String? = null

    private fun changed(uri: Uri, contacts: List<Long>) {
        val dirty = if (bySyncAdapter(uri)) "" else ", dirty=1"
        contacts.forEach { db.execSQL("UPDATE raw_contacts SET version=version+1$dirty WHERE _id=$it") }
    }

    /** The raw contacts that the rows chosen are, or belong to. */
    private fun contacts(uri: Uri, selection: String?, selectionArgs: Array<out String>?): List<Long> {
        val column = when (table(uri)) {
            RAW_CONTACTS -> RawContacts._ID
            DATA -> Data.RAW_CONTACT_ID
            else -> return emptyList()
        }
        return db.query(true, table(uri), arrayOf(column), selection, selectionArgs, null, null, null, null).use {
            buildList { while (it.moveToNext()) add(it.getLong(0)) }
        }
    }

    private fun bySyncAdapter(uri: Uri) =
        uri.getBooleanQueryParameter(ContactsContract.CALLER_IS_SYNCADAPTER, false)

    private fun table(uri: Uri): String = when (uri.path) {
        RawContacts.CONTENT_URI.path -> RAW_CONTACTS
        Data.CONTENT_URI.path -> DATA
        Settings.CONTENT_URI.path -> SETTINGS
        else -> throw IllegalArgumentException("not a table of the fake's: $uri")
    }

    private companion object {
        const val RAW_CONTACTS = "raw_contacts"
        const val DATA = "data"
        const val SETTINGS = "settings"
    }
}

/** A contact as the graph hands one over. Each entry is a field, its label and its value. */
fun contact(id: String, name: String, vararg entries: Triple<String, String?, String>): JSONObject =
    JSONObject().put("id", id).put("name", name).put(
        "entries",
        JSONArray(
            entries.map { (field, label, value) ->
                JSONObject().put("field", field).put("label", label ?: JSONObject.NULL).put("value", value)
            },
        ),
    )

/** JSON as plain values, which can be compared: `JSONObject` only equals itself. */
fun plain(json: Any?): Any? = when (json) {
    JSONObject.NULL -> null
    is JSONObject -> json.keys().asSequence().associateWith { plain(json.get(it)) }
    is JSONArray -> List(json.length()) { plain(json.get(it)) }
    else -> json
}
