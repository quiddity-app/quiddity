# WorkManager starts the worker and the system the service by class name, and the
# library's native methods are bound by theirs.
-keep class uk.co.aylett.quiddity.sync.** { *; }

# WorkManager keeps its jobs in a Room database, and Room finds the generated
# `WorkDatabase_Impl` by the name of `WorkDatabase` with `_Impl` added, at
# runtime. A release build that renames or strips either one crashes in
# `androidx.startup.InitializationProvider` before the app opens ("Failed to
# create an instance of class androidx.work.impl.WorkDatabase"). Keep the
# database and its generated implementation, and the constructors Room calls.
-keep class * extends androidx.room.RoomDatabase { <init>(); }
-keep class androidx.work.impl.WorkDatabase { *; }
-keep class androidx.work.impl.WorkDatabase_Impl { *; }
