# tauri-plugin-quiddity-contacts

The phone's side of `quiddity-contacts`: a Tauri plugin whose Rust side is the
`Store` that `reconcile` keeps in step, and whose Android library puts the
contacts in the system's. See `docs/Android contacts.md` for the design.

- **An app can't be a contacts provider on Android; it keeps an account.**
  Contacts are raw contacts of the `uk.co.aylett.quiddity.contacts` account.
  The account needs an authenticator and a sync adapter to be listed and
  editable, so both are declared (`Services.kt`) and do nothing: the app
  reconciles itself, while it runs.
- **Without `res/xml/contacts_structure.xml` the account is view-only**, as the
  first phone showed. Add a kind there only when `readContact` reads it. The
  contacts app rejects the whole file, back to view-only, if `name` or `photo`
  is missing or a tag is wrong, and no test here parses it as it does.
- **`SYNC1` is the contact as it was handed over**, as JSON. Without it an
  edit can't be told from what was already there, and `apply` can't merge.
  Don't use `SYNC1` for anything else, and don't drop it on an update.
- **Write as a sync adapter** (`asSyncAdapter`): otherwise the write marks the
  row dirty and comes back as an edit, forever, and a delete only flags.
- **A label must come back as it went** (`Fields.kt`). `other` is no label,
  on both sides, or the graph sees the phone as having edited a number.
- Only the kinds of data Quiddity has are replaced on a put (`MANAGED`, and of
  the events only a birthday), so a photo, ringtone or anniversary the user gave
  a contact stays.
- **A row's name has the version that was read in it**, and a write asserts it in
  its own batch: contacts apps don't stop for a reconcile, and an edit made since
  the read would be written over and its dirty flag cleared. `held` fails if a
  row is dirty for the same reason, or deleted, since a row left out would be
  made again. The next reconcile takes the edit in.
- **No cursor is a failure, not an empty answer** (`query`): read as empty, it
  would be the user having deleted everything.
- **The library has had little use on a device.** Its tests run on Robolectric, in
  CI's `android` job, as the other plugins' do. Robolectric has no contacts
  provider, which is an app of Android's own, so they run against
  `SystemContacts` (`Fakes.kt`), which has only the rules `PhoneBook` relies on:
  who a write is from, what makes a contact dirty or another version, and what a
  delete does. **What the real provider does beyond that isn't tested**, such as
  how it splits a name.
- The Rust side checks on every platform (it is all `Unavailable` off Android)
  but its Android half only with `--target aarch64-linux-android`. The giving up
  (`answer`) is apart from the call so that it is tested on any.
- **Every call but `enable` gives up after ten seconds** (`ANSWER`): one made as
  the activity goes away may never be answered, and the shell waits for a
  reconcile to end before it leaves a graph. `enable` waits on the user.
- Commands return objects (`{rows: [...]}` for lists): a result is an object.
- The plugin has no commands for the page. The shell calls it, and the page
  talks to the shell.
