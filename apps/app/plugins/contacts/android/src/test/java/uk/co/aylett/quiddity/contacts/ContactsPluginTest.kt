package uk.co.aylett.quiddity.contacts

import android.Manifest
import android.app.Activity
import android.app.Application
import android.provider.ContactsContract
import androidx.test.core.app.ApplicationProvider
import app.tauri.plugin.Invoke
import app.tauri.plugin.PluginHandle
import app.tauri.plugin.PluginManager
import com.fasterxml.jackson.databind.ObjectMapper
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** The calls as the Rust side makes them, by name and with JSON: see `Phone` in `src/lib.rs`. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ContactsPluginTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val mapper = ObjectMapper()
    private lateinit var plugin: ContactsPlugin
    private lateinit var handle: PluginHandle

    private val jane = contact("jane", "Jane Doe", Triple("phone", null, "0131 496 0000"))

    @Before
    fun load() {
        Robolectric.setupContentProvider(SystemContacts::class.java, ContactsContract.AUTHORITY)
        plugin = ContactsPlugin(Robolectric.buildActivity(Activity::class.java).setup().get())
        // It gives itself to the plugin, which asks it about permissions.
        handle = PluginHandle(PluginManager, "quiddity-contacts", plugin, "{}", mapper)
    }

    private fun allow() =
        shadowOf(app).grantPermissions(Manifest.permission.READ_CONTACTS, Manifest.permission.WRITE_CONTACTS)

    private enum class Answer { Resolved, Rejected }

    /** What [make] answers the call it is given, which it must do once. */
    private fun answer(command: String, args: String = "{}", make: (Invoke) -> Unit): Pair<Answer, Any?> {
        val answers = mutableListOf<Pair<Answer, Any?>>()
        val respond = { to: Long, data: String ->
            answers.add(Answer.entries[to.toInt()] to plain(JSONObject(data)))
            Unit
        }
        val resolved = Answer.Resolved.ordinal.toLong()
        val rejected = Answer.Rejected.ordinal.toLong()
        make(Invoke(1, command, resolved, rejected, respond, args, mapper))
        return answers.single()
    }

    private fun call(command: String, args: JSONObject = JSONObject()) =
        answer(command, args.toString()) { handle.invoke(it) }

    private fun status(permission: String, enabled: Boolean) =
        Answer.Resolved to mapOf("available" to true, "permission" to permission, "enabled" to enabled)

    @Test
    fun contactsAreOnOnceTheyAreAllowedAndTurnedOn() {
        assertEquals(status("prompt", false), call("status"))
        allow()
        assertEquals(status("granted", false), call("status"))
        assertEquals(status("granted", true), call("enable"))
        assertEquals(status("granted", true), call("status"))
        assertEquals(status("granted", false), call("disable"))
    }

    /** What the user's answer to the permission is passed to. */
    @Test
    fun turningContactsOnWaitsOnTheUsersAnswer() {
        val refused = answer("enable") { plugin.enableAfterPermission(it) }
        assertEquals(Answer.Rejected to mapOf("message" to "Quiddity wasn't allowed to use contacts"), refused)

        allow()
        assertEquals(status("granted", true), answer("enable") { plugin.enableAfterPermission(it) })
    }

    @Test
    fun aContactIsPutReadAndRemovedByItsRow() {
        val nothing = Answer.Resolved to emptyMap<String, Any>()
        assertEquals(nothing, call("put", JSONObject().put("row", JSONObject.NULL).put("contact", jane)))
        val row = heldRow()
        assertEquals(Answer.Resolved to mapOf("rows" to emptyList<Any>()), call("edited"))

        // The same row, not another.
        assertEquals(nothing, call("put", JSONObject().put("row", row).put("contact", jane)))
        assertEquals(nothing, call("remove", JSONObject().put("row", heldRow())))
        assertEquals(Answer.Resolved to mapOf("rows" to emptyList<Any>()), call("held"))
    }

    /** The one row held, which has [jane] in it. */
    private fun heldRow(): String {
        val (_, held) = call("held")
        val row = ((held as Map<*, *>)["rows"] as List<*>).single() as Map<*, *>
        assertEquals(plain(jane), row["contact"])
        return row["row"] as String
    }

    /** An exception would leave the shell to wait out its ten seconds. */
    @Test
    fun aFailureIsAnswered() {
        assertEquals(Answer.Rejected, call("put", JSONObject().put("row", "not a row").put("contact", jane)).first)
        assertEquals(Answer.Rejected, call("put").first)
    }
}
