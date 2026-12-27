package uk.co.aylett.quiddity.contacts

import android.accounts.Account
import android.accounts.AccountManager
import android.content.ContentProviderOperation
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.net.Uri
import android.provider.ContactsContract
import android.provider.ContactsContract.CommonDataKinds.Email
import android.provider.ContactsContract.CommonDataKinds.Event
import android.provider.ContactsContract.CommonDataKinds.Nickname
import android.provider.ContactsContract.CommonDataKinds.Note
import android.provider.ContactsContract.CommonDataKinds.Organization
import android.provider.ContactsContract.CommonDataKinds.Phone
import android.provider.ContactsContract.CommonDataKinds.Photo
import android.provider.ContactsContract.CommonDataKinds.StructuredName
import android.provider.ContactsContract.CommonDataKinds.StructuredPostal
import android.provider.ContactsContract.CommonDataKinds.Website
import android.provider.ContactsContract.Data
import android.provider.ContactsContract.RawContacts
import android.provider.ContactsContract.Settings
import org.json.JSONArray
import org.json.JSONObject

/**
 * Quiddity's contacts in the system's, under an account of their own.
 *
 * A contact is a raw contact of that account, whose `SOURCE_ID` is the
 * entity's ID, and whose `SYNC1` is the contact as it was handed over, as
 * JSON, so that an edit can be told from what was already there. A contact
 * the user edited, made or deleted is *dirty*, which the system sets and we
 * clear when we put it back. Contacts are JSON here as they are in
 * `quiddity-contacts`: `{id, name, entries: [{field, label, value}]}`.
 *
 * A row is named for the raw contact and the version of it that was read, and
 * a write to one that has changed since is refused: contacts apps go on while
 * we do, and an edit we haven't read would be replaced and never heard of.
 *
 * Everything is written as a sync adapter, which is how the system is told
 * the change isn't the user's: it doesn't mark the row dirty, and a delete
 * really deletes.
 */
class PhoneBook(private val context: Context) {
    private val resolver = context.contentResolver
    private val account = Account(ACCOUNT_NAME, ACCOUNT_TYPE)

    fun enabled(): Boolean =
        AccountManager.get(context).getAccountsByType(ACCOUNT_TYPE).isNotEmpty()

    /** Makes the account, and says its contacts are to be shown. */
    fun enable() {
        AccountManager.get(context).addAccountExplicitly(account, null, null)
        android.content.ContentResolver.setIsSyncable(account, ContactsContract.AUTHORITY, 1)
        android.content.ContentResolver.setSyncAutomatically(account, ContactsContract.AUTHORITY, true)
        // Without this a contact in no group isn't listed, and ours aren't in any.
        val visible = ContentValues().apply {
            put(Settings.ACCOUNT_NAME, ACCOUNT_NAME)
            put(Settings.ACCOUNT_TYPE, ACCOUNT_TYPE)
            put(Settings.UNGROUPED_VISIBLE, 1)
            put(Settings.SHOULD_SYNC, 1)
        }
        try {
            resolver.insert(asSyncAdapter(Settings.CONTENT_URI), visible)
        } catch (e: Exception) {
            // Already there from an earlier time.
            resolver.update(
                asSyncAdapter(Settings.CONTENT_URI),
                visible,
                "${Settings.ACCOUNT_NAME}=? AND ${Settings.ACCOUNT_TYPE}=?",
                arrayOf(ACCOUNT_NAME, ACCOUNT_TYPE),
            )
        }
    }

    /** Removes the account, and with it every contact kept under it. */
    fun disable() {
        AccountManager.get(context).removeAccountExplicitly(account)
    }

    /** The contacts that were edited, made or deleted since they were put. */
    fun edited(): JSONArray {
        val rows = JSONArray()
        // What is left of a contact the graph had is the phone's alone: an edit
        // to it isn't taken in, only its deletion, so that it goes.
        val kept = "(${RawContacts.SYNC2} IS NULL OR ${RawContacts.SYNC2}!='$RELEASED')"
        rawContacts("((${RawContacts.DIRTY}=1 AND $kept) OR ${RawContacts.DELETED}=1)") { raw ->
            val contact = if (raw.deleted) {
                emptyContact(raw.sourceId)
            } else {
                readContact(raw.row.id, raw.sourceId)
            }
            rows.put(
                JSONObject()
                    .put("row", raw.row.toString())
                    .put("id", raw.sourceId ?: JSONObject.NULL)
                    .put("base", raw.base ?: JSONObject.NULL)
                    .put("contact", contact)
                    .put("deleted", raw.deleted),
            )
        }
        return rows
    }

    /**
     * Every contact that was handed over, as it was. Fails if one of them has
     * an edit or was deleted, which was since [edited] was asked: put to these
     * rows, the graph's contact would replace the edit, and one left out would
     * be made again.
     */
    fun held(): JSONArray {
        val rows = JSONArray()
        rawContacts("${RawContacts.SYNC1} IS NOT NULL") { raw ->
            val base = raw.base ?: return@rawContacts
            check(!raw.dirty && !raw.deleted) { "a contact was edited while the contacts were being read" }
            rows.put(JSONObject().put("row", raw.row.toString()).put("contact", base))
        }
        return rows
    }

    /**
     * The contacts made on the phone that are waiting for the user to say which
     * page they are. One edited since is among [edited] and not these.
     */
    fun waiting(): JSONArray {
        val rows = JSONArray()
        rawContacts("${RawContacts.SYNC2}='$WAITING' AND ${RawContacts.DIRTY}=0 AND ${RawContacts.DELETED}=0") { raw ->
            rows.put(
                JSONObject()
                    .put("row", raw.row.toString())
                    .put("contact", readContact(raw.row.id, raw.sourceId)),
            )
        }
        return rows
    }

    /** Leaves a contact as it is, waiting, and no longer edited. */
    fun hold(row: String) {
        val read = Row.parse(row)
        val held = ContentProviderOperation.newUpdate(asSyncAdapter(RawContacts.CONTENT_URI))
            .withSelection("${RawContacts._ID}=?", arrayOf(read.id.toString()))
            .withValue(RawContacts.SYNC2, WAITING)
            .withValue(RawContacts.DIRTY, 0)
            .build()
        resolver.applyBatch(ContactsContract.AUTHORITY, arrayListOf(unchanged(read), held))
    }

    /**
     * Moves what only the contact in `from` has on to the one in `into`, which
     * is the same entity's, and deletes `from`. What `from` was handed over is
     * the graph's, and `into` is given that.
     */
    fun merge(from: String, into: String) {
        val source = Row.parse(from)
        val target = Row.parse(into)
        val handed = items(handedOver(source.id))
        val rows = data(target.id)
        val has = items(readContact(target.id, null))
        val ops = arrayListOf(unchanged(source), unchanged(target))
        for (values in copies(source.id)) {
            val mimeType = values.getAsString(Data.MIMETYPE)
            val datum = data(source.id).first { it.id == values.getAsLong(Data._ID) }
            val item = item(datum)
            val wanted = when {
                // One name and one photo: those of the contact kept win.
                mimeType == StructuredName.CONTENT_ITEM_TYPE || mimeType == Photo.CONTENT_ITEM_TYPE ->
                    rows.none { it.mimeType == mimeType }
                item != null -> handed.none { it.sameValue(item) } && has.none { it.sameValue(item) }
                else -> rows.none {
                    it.mimeType == mimeType && it.data1 == datum.data1 && it.data4 == datum.data4
                }
            }
            // The same job, but the one going says more of it: its department, say.
            val same = rows.firstOrNull {
                mimeType == Organization.CONTENT_ITEM_TYPE && it.mimeType == mimeType &&
                    it.data1 == datum.data1 && it.data4 == datum.data4
            }
            if (same != null && datum.more && !same.more) {
                val extra = ContentValues()
                (5..10).map { "data$it" }.forEach { extra.put(it, values.getAsString(it)) }
                ops.add(
                    ContentProviderOperation.newUpdate(asSyncAdapter(Data.CONTENT_URI))
                        .withSelection("${Data._ID}=?", arrayOf(same.id.toString()))
                        .withValues(extra)
                        .build(),
                )
            }
            if (!wanted) continue
            values.remove(Data._ID)
            ops.add(
                ContentProviderOperation.newInsert(asSyncAdapter(Data.CONTENT_URI))
                    .withValues(values)
                    .withValue(Data.RAW_CONTACT_ID, target.id)
                    .build(),
            )
        }
        ops.add(
            ContentProviderOperation.newDelete(asSyncAdapter(RawContacts.CONTENT_URI))
                .withSelection("${RawContacts._ID}=?", arrayOf(source.id.toString()))
                .build(),
        )
        resolver.applyBatch(ContactsContract.AUTHORITY, ops)
    }

    /** Each row of a contact's data, with every column it can be copied by. */
    private fun copies(rawId: Long): List<ContentValues> {
        val columns = arrayOf(Data._ID, Data.MIMETYPE) + (1..15).map { "data$it" }
        val cursor = query(
            Data.CONTENT_URI,
            columns,
            "${Data.RAW_CONTACT_ID}=?",
            arrayOf(rawId.toString()),
            "${Data._ID} ASC",
        )
        return cursor.use {
            buildList {
                while (it.moveToNext()) {
                    val values = ContentValues()
                    columns.forEachIndexed { i, column ->
                        // `data14` is the provider's own name for a photo's file.
                        if (column != "data14" && !it.isNull(i)) {
                            if (it.getType(i) == Cursor.FIELD_TYPE_BLOB) {
                                values.put(column, it.getBlob(i))
                            } else {
                                values.put(column, it.getString(i))
                            }
                        }
                    }
                    add(values)
                }
            }
        }
    }

    /**
     * Makes a contact, or replaces what the one in `row` was handed over as with
     * `contact`, and says it was handed over as that. Only what was handed over
     * is ever taken off a contact: a photo, a website the graph has nowhere for,
     * or a company's department stays.
     */
    fun put(row: String?, contact: JSONObject) {
        val ops = ArrayList<ContentProviderOperation>()
        val read = row?.let(Row::parse)
        val sourceId = contact.optString("id").takeIf { it.isNotEmpty() }
        if (read == null) {
            ops.add(
                ContentProviderOperation.newInsert(asSyncAdapter(RawContacts.CONTENT_URI))
                    .withValue(RawContacts.ACCOUNT_NAME, ACCOUNT_NAME)
                    .withValue(RawContacts.ACCOUNT_TYPE, ACCOUNT_TYPE)
                    .withValue(RawContacts.SOURCE_ID, sourceId)
                    .withValue(RawContacts.SYNC1, contact.toString())
                    .build(),
            )
            for (values in dataRows(contact)) {
                ops.add(
                    ContentProviderOperation.newInsert(asSyncAdapter(Data.CONTENT_URI))
                        .withValueBackReference(Data.RAW_CONTACT_ID, 0)
                        .withValues(values)
                        .build(),
                )
            }
        } else {
            ops.add(unchanged(read))
            replace(ops, read.id, handedOver(read.id), contact)
            ops.add(
                ContentProviderOperation.newUpdate(asSyncAdapter(RawContacts.CONTENT_URI))
                    .withSelection("${RawContacts._ID}=?", arrayOf(read.id.toString()))
                    .withValue(RawContacts.SOURCE_ID, sourceId)
                    .withValue(RawContacts.SYNC1, contact.toString())
                    .withValue(RawContacts.SYNC2, null)
                    .withValue(RawContacts.DIRTY, 0)
                    .withValue(RawContacts.DELETED, 0)
                    .build(),
            )
        }
        resolver.applyBatch(ContactsContract.AUTHORITY, ops)
    }

    /**
     * Takes off a contact what it was handed over as, when the graph has none
     * for it. One with anything else on it stays, handed over as nothing, and
     * one with nothing else is deleted.
     */
    fun release(row: String) {
        val read = Row.parse(row)
        val handed = handedOver(read.id)
        val rows = data(read.id)
        val ops = arrayListOf(unchanged(read))
        val left = replace(ops, read.id, handed, emptyContact(null))
        // The name goes only with the contact, and only if it is the graph's.
        val named = rows.any {
            it.mimeType == StructuredName.CONTENT_ITEM_TYPE && it.data1 != handed?.optString("name")
        }
        if (left || named) {
            val update = ContentProviderOperation.newUpdate(asSyncAdapter(RawContacts.CONTENT_URI))
                .withSelection("${RawContacts._ID}=?", arrayOf(read.id.toString()))
                .withValue(RawContacts.SYNC1, null)
                .withValue(RawContacts.SYNC2, if (handed != null) RELEASED else null)
                .withValue(RawContacts.DIRTY, 0)
            // One that was a page's is no longer: deleting it takes nothing
            // off the page, and another graph never hears of it.
            if (handed != null) {
                update.withValue(RawContacts.SOURCE_ID, null)
            }
            ops.add(update.build())
        } else {
            ops.add(
                ContentProviderOperation.newDelete(asSyncAdapter(RawContacts.CONTENT_URI))
                    .withSelection("${RawContacts._ID}=?", arrayOf(read.id.toString()))
                    .build(),
            )
        }
        resolver.applyBatch(ContactsContract.AUTHORITY, ops)
    }

    /** The contact a raw contact was last handed over as, if it was. */
    private fun handedOver(rawId: Long): JSONObject? {
        var base: JSONObject? = null
        rawContacts("${RawContacts._ID}=$rawId") { base = it.base }
        return base
    }

    /** A row of a raw contact's data, as far as it is read. */
    private class Datum(
        val id: Long,
        val mimeType: String,
        val data1: String,
        val data2: Int,
        val data3: String?,
        val data4: String,
        /** Whether it has a column that isn't read into an entry, such as a department. */
        val more: Boolean,
    )

    private fun data(rawId: Long): List<Datum> {
        val columns = arrayOf(Data._ID, Data.MIMETYPE, Data.DATA1, Data.DATA2, Data.DATA3, Data.DATA4) +
            (5..10).map { "data$it" }
        val cursor = query(
            Data.CONTENT_URI,
            columns,
            "${Data.RAW_CONTACT_ID}=?",
            arrayOf(rawId.toString()),
            "${Data._ID} ASC",
        )
        return cursor.use {
            buildList {
                while (it.moveToNext()) {
                    add(
                        Datum(
                            it.getLong(0),
                            it.getString(1),
                            it.getString(2)?.trim().orEmpty(),
                            it.getInt(3),
                            it.getString(4),
                            it.getString(5)?.trim().orEmpty(),
                            (6 until columns.size).any { column -> !it.getString(column).isNullOrEmpty() },
                        ),
                    )
                }
            }
        }
    }

    /** One entry of a contact. */
    private data class Item(val field: String, val label: String?, val value: String) {
        fun same(other: Item) =
            field == other.field && value == other.value &&
                label?.trim()?.lowercase() == other.label?.trim()?.lowercase()

        fun sameValue(other: Item) = field == other.field && value == other.value
    }

    private fun items(contact: JSONObject?): MutableList<Item> {
        val entries = contact?.optJSONArray("entries") ?: JSONArray()
        return MutableList(entries.length()) {
            val e = entries.getJSONObject(it)
            val label = if (e.isNull("label")) null else e.optString("label")
            Item(e.optString("field"), label, e.optString("value").trim())
        }
    }

    /** The entry a row is, if it is a kind an entry can be, but for an organisation's. */
    private fun item(datum: Datum): Item? {
        val labelled = { field: String, kinds: Kinds ->
            Item(field, kinds.labelOf(datum.data2, datum.data3), datum.data1)
        }
        val item = when (datum.mimeType) {
            Phone.CONTENT_ITEM_TYPE -> labelled("phone", Kinds.phones)
            Email.CONTENT_ITEM_TYPE -> labelled("email", Kinds.emails)
            StructuredPostal.CONTENT_ITEM_TYPE -> labelled("address", Kinds.addresses)
            Nickname.CONTENT_ITEM_TYPE -> Item("nickname", null, datum.data1)
            Website.CONTENT_ITEM_TYPE -> Item("website", null, datum.data1)
            Note.CONTENT_ITEM_TYPE -> Item("note", null, datum.data1)
            Event.CONTENT_ITEM_TYPE ->
                if (datum.data2 == Event.TYPE_BIRTHDAY) Item("birthday", null, datum.data1) else null
            else -> null
        }
        return item?.takeIf { it.value.isNotEmpty() }
    }

    private fun take(from: MutableList<Item>, matching: (Item) -> Boolean): Boolean {
        val at = from.indexOfFirst(matching)
        if (at >= 0) from.removeAt(at)
        return at >= 0
    }

    /**
     * Adds to `ops` what makes a raw contact handed over as `handed` have
     * `contact`: a row that is wanted stays as it is, with all its columns and
     * any label of the phone's own, one that was handed over and isn't wanted
     * goes, and any other is the user's and stays. Says whether anything but
     * the name is left.
     */
    private fun replace(
        ops: ArrayList<ContentProviderOperation>,
        rawId: Long,
        handed: JSONObject?,
        contact: JSONObject,
    ): Boolean {
        val rows = data(rawId)
        val before = items(handed)
        val wanted = items(contact)
        var left = false

        fun delete(datum: Datum) {
            ops.add(
                ContentProviderOperation.newDelete(asSyncAdapter(Data.CONTENT_URI))
                    .withSelection("${Data._ID}=?", arrayOf(datum.id.toString()))
                    .build(),
            )
        }

        fun insert(values: ContentValues) {
            ops.add(
                ContentProviderOperation.newInsert(asSyncAdapter(Data.CONTENT_URI))
                    .withValue(Data.RAW_CONTACT_ID, rawId)
                    .withValues(values)
                    .build(),
            )
        }

        // Rows that are just what is wanted are claimed first.
        val unclaimed = ArrayList<Pair<Datum, Item>>()
        for (datum in rows) {
            val item = item(datum)
            when {
                item == null -> if (datum.mimeType !in PLACED) left = true
                take(wanted) { it.same(item) } -> {
                    take(before) { it.same(item) }
                    left = true
                }
                else -> unclaimed.add(datum to item)
            }
        }
        val all = items(contact)
        for ((datum, item) in unclaimed) {
            val handedOver = before.any { it.same(item) }
            if (!handedOver && take(wanted) { it.sameValue(item) }) {
                take(before) { it.sameValue(item) }
                left = true
            } else if (handedOver) {
                take(before) { it.same(item) }
                delete(datum)
            } else if (all.none { it.sameValue(item) } && take(before) { it.sameValue(item) }) {
                // Under a label of the phone's own, it goes only once the
                // graph has its value no longer.
                delete(datum)
            } else {
                left = true
            }
        }

        // A company and its job title are one row, changed where it is so that
        // what else it says of the job stays.
        val organisations = rows.filter { it.mimeType == Organization.CONTENT_ITEM_TYPE }.map { datum ->
            fun keep(field: String, value: String): String? = when {
                value.isEmpty() -> null
                take(wanted) { it.field == field && it.value == value } -> {
                    take(before) { it.field == field && it.value == value }
                    value
                }
                take(before) { it.field == field && it.value == value } -> null
                else -> value
            }
            datum to mutableListOf(keep("organisation", datum.data1), keep("job-title", datum.data4))
        }
        for ((column, field) in listOf("organisation", "job-title").withIndex()) {
            for ((_, parts) in organisations) {
                if (parts[column] != null) continue
                val next = wanted.firstOrNull { it.field == field } ?: continue
                wanted.remove(next)
                parts[column] = next.value
            }
        }
        for ((datum, parts) in organisations) {
            val (company, title) = parts
            if (company == null && title == null && !datum.more) {
                delete(datum)
                continue
            }
            left = true
            if (company.orEmpty() != datum.data1 || title.orEmpty() != datum.data4) {
                ops.add(
                    ContentProviderOperation.newUpdate(asSyncAdapter(Data.CONTENT_URI))
                        .withSelection("${Data._ID}=?", arrayOf(datum.id.toString()))
                        .withValue(Organization.COMPANY, company)
                        .withValue(Organization.TITLE, title)
                        .build(),
                )
            }
        }

        // The name is replaced whole, unless it is the one there already: a
        // given and family name the user's app wrote stay with it.
        val name = contact.optString("name")
        val names = rows.filter { it.mimeType == StructuredName.CONTENT_ITEM_TYPE }
        if (name.isNotEmpty() && names.none { it.data1 == name }) {
            names.forEach(::delete)
            insert(nameRow(name))
        }

        val unplaced = JSONArray()
        wanted.forEach {
            unplaced.put(JSONObject().put("field", it.field).put("label", it.label ?: JSONObject.NULL).put("value", it.value))
        }
        dataRows(JSONObject().put("entries", unplaced)).forEach(::insert)
        return left
    }

    /** Deletes a contact, for good. */
    fun remove(row: String) {
        val read = Row.parse(row)
        val delete = ContentProviderOperation.newDelete(asSyncAdapter(RawContacts.CONTENT_URI))
            .withSelection("${RawContacts._ID}=?", arrayOf(read.id.toString()))
            .build()
        resolver.applyBatch(ContactsContract.AUTHORITY, arrayListOf(unchanged(read), delete))
    }

    /** Fails the batch it is in, before anything is written, if [row] isn't as it was read. */
    private fun unchanged(row: Row): ContentProviderOperation =
        ContentProviderOperation.newAssertQuery(asSyncAdapter(RawContacts.CONTENT_URI))
            .withSelection(
                "${RawContacts._ID}=? AND ${RawContacts.VERSION}=?",
                arrayOf(row.id.toString(), row.version.toString()),
            )
            .withExpectedCount(1)
            .build()

    /**
     * A raw contact as it was when it was read. The system counts a contact's
     * versions, going up with any change to it or its data.
     */
    private class Row(val id: Long, val version: Long) {
        override fun toString() = "$id:$version"

        companion object {
            fun parse(row: String) = Row(row.substringBefore(':').toLong(), row.substringAfter(':').toLong())
        }
    }

    private class Raw(
        val row: Row,
        val sourceId: String?,
        val dirty: Boolean,
        val deleted: Boolean,
        val base: JSONObject?,
    )

    /**
     * The rows asked for. The system gives none at all, rather than an empty
     * set, when its contacts fail: taken for empty, that would be the user
     * having deleted everything.
     */
    private fun query(
        uri: Uri,
        columns: Array<String>,
        where: String,
        args: Array<String>,
        order: String? = null,
    ): Cursor = checkNotNull(resolver.query(asSyncAdapter(uri), columns, where, args, order)) {
        "the system's contacts didn't answer"
    }

    private fun rawContacts(where: String, each: (Raw) -> Unit) {
        val cursor = query(
            RawContacts.CONTENT_URI,
            arrayOf(
                RawContacts._ID,
                RawContacts.VERSION,
                RawContacts.SOURCE_ID,
                RawContacts.DIRTY,
                RawContacts.DELETED,
                RawContacts.SYNC1,
            ),
            "${RawContacts.ACCOUNT_TYPE}=? AND ${RawContacts.ACCOUNT_NAME}=? AND $where",
            arrayOf(ACCOUNT_TYPE, ACCOUNT_NAME),
        )
        // Read them all before calling back, which writes.
        val raws = ArrayList<Raw>()
        cursor.use {
            while (it.moveToNext()) {
                val base = it.getString(5)?.let { json ->
                    try {
                        JSONObject(json)
                    } catch (e: org.json.JSONException) {
                        null
                    }
                }
                val row = Row(it.getLong(0), it.getLong(1))
                raws.add(Raw(row, it.getString(2), it.getInt(3) != 0, it.getInt(4) != 0, base))
            }
        }
        raws.forEach(each)
    }

    private fun emptyContact(id: String?) =
        JSONObject().put("id", id ?: "").put("name", "").put("entries", JSONArray())

    /** What the user sees of one raw contact, as a contact. */
    private fun readContact(rawId: Long, sourceId: String?): JSONObject {
        var name = ""
        val entries = JSONArray()
        val titles = ArrayList<String>()
        val cursor = query(
            Data.CONTENT_URI,
            arrayOf(Data.MIMETYPE, Data.DATA1, Data.DATA2, Data.DATA3, Data.DATA4),
            "${Data.RAW_CONTACT_ID}=?",
            arrayOf(rawId.toString()),
            "${Data._ID} ASC",
        )
        cursor.use {
            while (it.moveToNext()) {
                val data1 = it.getString(1)?.trim().orEmpty()
                // DATA2 is a kind for some data and a name for others.
                val kind = { it.getInt(2) }
                val custom = { it.getString(3) }
                when (it.getString(0)) {
                    StructuredName.CONTENT_ITEM_TYPE -> if (name.isEmpty()) name = data1
                    Phone.CONTENT_ITEM_TYPE ->
                        entry(entries, "phone", Kinds.phones.labelOf(kind(), custom()), data1)
                    Email.CONTENT_ITEM_TYPE ->
                        entry(entries, "email", Kinds.emails.labelOf(kind(), custom()), data1)
                    StructuredPostal.CONTENT_ITEM_TYPE ->
                        entry(entries, "address", Kinds.addresses.labelOf(kind(), custom()), data1)
                    Organization.CONTENT_ITEM_TYPE -> {
                        entry(entries, "organisation", null, data1)
                        it.getString(4)?.trim()?.let { title -> titles.add(title) }
                    }
                    Nickname.CONTENT_ITEM_TYPE -> entry(entries, "nickname", null, data1)
                    Website.CONTENT_ITEM_TYPE -> entry(entries, "website", null, data1)
                    Note.CONTENT_ITEM_TYPE -> entry(entries, "note", null, data1)
                    Event.CONTENT_ITEM_TYPE ->
                        if (kind() == Event.TYPE_BIRTHDAY) entry(entries, "birthday", null, data1)
                }
            }
        }
        titles.forEach { entry(entries, "job-title", null, it) }
        return JSONObject().put("id", sourceId ?: "").put("name", name).put("entries", entries)
    }

    private fun entry(into: JSONArray, field: String, label: String?, value: String) {
        if (value.isEmpty()) return
        into.put(
            JSONObject()
                .put("field", field)
                .put("label", label ?: JSONObject.NULL)
                .put("value", value),
        )
    }

    /** The rows of data a contact is, for a raw contact to be given. */
    private fun dataRows(contact: JSONObject): List<ContentValues> {
        val rows = ArrayList<ContentValues>()
        val name = contact.optString("name")
        if (name.isNotEmpty()) rows.add(nameRow(name))
        val entries = contact.optJSONArray("entries") ?: JSONArray()
        val companies = ArrayList<String>()
        val titles = ArrayList<String>()
        for (i in 0 until entries.length()) {
            val e = entries.getJSONObject(i)
            val value = e.optString("value")
            val label = if (e.isNull("label")) null else e.optString("label")
            when (e.optString("field")) {
                "phone" -> {
                    val (kind, custom) = Kinds.phones.kindOf(label)
                    rows.add(
                        row(Phone.CONTENT_ITEM_TYPE).apply {
                            put(Phone.NUMBER, value)
                            put(Phone.TYPE, kind)
                            put(Phone.LABEL, custom)
                        },
                    )
                }
                "email" -> {
                    val (kind, custom) = Kinds.emails.kindOf(label)
                    rows.add(
                        row(Email.CONTENT_ITEM_TYPE).apply {
                            put(Email.ADDRESS, value)
                            put(Email.TYPE, kind)
                            put(Email.LABEL, custom)
                        },
                    )
                }
                "address" -> {
                    val (kind, custom) = Kinds.addresses.kindOf(label)
                    rows.add(
                        row(StructuredPostal.CONTENT_ITEM_TYPE).apply {
                            put(StructuredPostal.FORMATTED_ADDRESS, value)
                            put(StructuredPostal.TYPE, kind)
                            put(StructuredPostal.LABEL, custom)
                        },
                    )
                }
                "organisation" -> companies.add(value)
                "job-title" -> titles.add(value)
                "nickname" ->
                    rows.add(row(Nickname.CONTENT_ITEM_TYPE).apply { put(Nickname.NAME, value) })
                "website" ->
                    rows.add(row(Website.CONTENT_ITEM_TYPE).apply { put(Website.URL, value) })
                "note" -> rows.add(row(Note.CONTENT_ITEM_TYPE).apply { put(Note.NOTE, value) })
                "birthday" ->
                    rows.add(
                        row(Event.CONTENT_ITEM_TYPE).apply {
                            put(Event.START_DATE, value)
                            put(Event.TYPE, Event.TYPE_BIRTHDAY)
                        },
                    )
            }
        }
        // A company and a job title are one row, as the contacts app has them:
        // the nth company with the nth title, and what is left over alone.
        for (i in 0 until maxOf(companies.size, titles.size)) {
            rows.add(
                row(Organization.CONTENT_ITEM_TYPE).apply {
                    put(Organization.COMPANY, companies.getOrNull(i))
                    put(Organization.TITLE, titles.getOrNull(i))
                },
            )
        }
        return rows
    }

    private fun nameRow(name: String) =
        row(StructuredName.CONTENT_ITEM_TYPE).apply { put(StructuredName.DISPLAY_NAME, name) }

    private fun row(mimeType: String) = ContentValues().apply { put(Data.MIMETYPE, mimeType) }

    private fun asSyncAdapter(uri: Uri): Uri = uri.buildUpon()
        .appendQueryParameter(ContactsContract.CALLER_IS_SYNCADAPTER, "true")
        .appendQueryParameter(RawContacts.ACCOUNT_NAME, ACCOUNT_NAME)
        .appendQueryParameter(RawContacts.ACCOUNT_TYPE, ACCOUNT_TYPE)
        .build()

    companion object {
        const val ACCOUNT_TYPE = "uk.co.aylett.quiddity.contacts"
        const val ACCOUNT_NAME = "Quiddity"

        /** `SYNC2` of what is left of a contact the graph had. */
        private const val RELEASED = "released"

        /** `SYNC2` of a contact that is waiting for the user. */
        private const val WAITING = "waiting"

        /** The kinds of row that are placed apart from the entries they make. */
        private val PLACED = arrayOf(
            StructuredName.CONTENT_ITEM_TYPE,
            Organization.CONTENT_ITEM_TYPE,
        )
    }
}
