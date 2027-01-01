package org.skyrod.subverse

import android.Manifest
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.CalendarContract
import android.provider.ContactsContract
import android.provider.ContactsContract.CommonDataKinds
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.skyrod.subverse.ffi.NativeAttendeeField
import org.skyrod.subverse.ffi.NativeCalendarEventRecord
import org.skyrod.subverse.ffi.NativeCalendarRecord
import org.skyrod.subverse.ffi.NativeContactRecord
import org.skyrod.subverse.ffi.NativeEmailField
import org.skyrod.subverse.ffi.NativeLocationExtra
import org.skyrod.subverse.ffi.NativeLocationRecord
import org.skyrod.subverse.ffi.NativePhoneField
import org.skyrod.subverse.ffi.NativePostalAddress
import org.skyrod.subverse.ffi.OsDataDomain
import org.skyrod.subverse.ffi.OsPermissionStatus
import org.skyrod.subverse.ffi.SubverseNode

class AndroidPimBridge(
    private val appContext: Context,
    private val nodeProvider: () -> SubverseNode?
) {
    private val prefs = appContext.getSharedPreferences("subverse_pim", Context.MODE_PRIVATE)
    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile
    private var permissionRequester: ((Array<String>) -> Unit)? = null

    private val permLock = Any()
    private var pendingContactsDeferred: CompletableDeferred<Boolean>? = null
    private var pendingCalendarDeferred: CompletableDeferred<Boolean>? = null
    private var pendingLocationDeferred: CompletableDeferred<Boolean>? = null

    @Volatile
    private var contactsObserverRegistered = false

    @Volatile
    private var calendarObserverRegistered = false

    @Volatile
    private var locationUpdatesRegistered = false

    private var contactsDebounceJob: Job? = null
    private var calendarDebounceJob: Job? = null

    private val locationListener = object : LocationListener {
        override fun onLocationChanged(location: Location) {
            val rec = mapAndroidLocation(location)
            SubverseRuntime.ioScope.launch {
                val node = nodeProvider() ?: return@launch
                runCatching { node.syncNativeLocation(rec) }
            }
        }

        @Deprecated("Deprecated in Java")
        override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) {}
        override fun onProviderEnabled(provider: String) {}
        override fun onProviderDisabled(provider: String) {}
    }

    private val contactsObserver = object : ContentObserver(mainHandler) {
        override fun onChange(selfChange: Boolean) {
            contactsDebounceJob?.cancel()
            contactsDebounceJob = SubverseRuntime.ioScope.launch {
                delay(1_500L)
                syncContactsNow()
            }
        }
    }

    private val calendarObserver = object : ContentObserver(mainHandler) {
        override fun onChange(selfChange: Boolean) {
            calendarDebounceJob?.cancel()
            calendarDebounceJob = SubverseRuntime.ioScope.launch {
                delay(1_500L)
                syncCalendarNow()
            }
        }
    }

    fun attachPermissionRequester(requester: (Array<String>) -> Unit) {
        permissionRequester = requester
    }

    fun detachPermissionRequester() {
        permissionRequester = null
        synchronized(permLock) {
            pendingContactsDeferred?.complete(false)
            pendingContactsDeferred = null
            pendingCalendarDeferred?.complete(false)
            pendingCalendarDeferred = null
            pendingLocationDeferred?.complete(false)
            pendingLocationDeferred = null
        }
    }

    fun onPermissionsResult(results: Map<String, Boolean>) {
        if (results.containsKey(Manifest.permission.READ_CONTACTS)) {
            val granted = results[Manifest.permission.READ_CONTACTS] == true
            prefs.edit().putBoolean("requested_contacts", true).apply()
            synchronized(permLock) {
                pendingContactsDeferred?.complete(granted)
                pendingContactsDeferred = null
            }
        }
        if (results.containsKey(Manifest.permission.READ_CALENDAR)) {
            val granted = results[Manifest.permission.READ_CALENDAR] == true
            prefs.edit().putBoolean("requested_calendar", true).apply()
            synchronized(permLock) {
                pendingCalendarDeferred?.complete(granted)
                pendingCalendarDeferred = null
            }
        }
        if (results.containsKey(Manifest.permission.ACCESS_FINE_LOCATION) ||
            results.containsKey(Manifest.permission.ACCESS_COARSE_LOCATION)
        ) {
            val granted = results[Manifest.permission.ACCESS_FINE_LOCATION] == true ||
                results[Manifest.permission.ACCESS_COARSE_LOCATION] == true
            prefs.edit().putBoolean("requested_location", true).apply()
            synchronized(permLock) {
                pendingLocationDeferred?.complete(granted)
                pendingLocationDeferred = null
            }
        }
    }

    private fun hasAnyLocationPermission(): Boolean {
        val fine = ContextCompat.checkSelfPermission(
            appContext,
            Manifest.permission.ACCESS_FINE_LOCATION
        ) == PackageManager.PERMISSION_GRANTED
        val coarse = ContextCompat.checkSelfPermission(
            appContext,
            Manifest.permission.ACCESS_COARSE_LOCATION
        ) == PackageManager.PERMISSION_GRANTED
        return fine || coarse
    }

    fun osPermissionStatus(domain: OsDataDomain): OsPermissionStatus {
        val granted = when (domain) {
            OsDataDomain.CONTACTS ->
                ContextCompat.checkSelfPermission(appContext, Manifest.permission.READ_CONTACTS) ==
                    PackageManager.PERMISSION_GRANTED
            OsDataDomain.CALENDAR ->
                ContextCompat.checkSelfPermission(appContext, Manifest.permission.READ_CALENDAR) ==
                    PackageManager.PERMISSION_GRANTED
            OsDataDomain.LOCATION -> hasAnyLocationPermission()
        }
        if (granted) return OsPermissionStatus.GRANTED
        val requestedKey = when (domain) {
            OsDataDomain.CONTACTS -> "requested_contacts"
            OsDataDomain.CALENDAR -> "requested_calendar"
            OsDataDomain.LOCATION -> "requested_location"
        }
        return if (prefs.getBoolean(requestedKey, false)) {
            OsPermissionStatus.DENIED
        } else {
            OsPermissionStatus.NOT_DETERMINED
        }
    }

    fun ensureOsDomainStarted(domain: OsDataDomain): Boolean {
        var status = osPermissionStatus(domain)
        if (status == OsPermissionStatus.NOT_DETERMINED) {
            val granted = requestPermissionBlocking(domain)
            status = if (granted) OsPermissionStatus.GRANTED else osPermissionStatus(domain)
        }
        if (status != OsPermissionStatus.GRANTED) {
            return false
        }
        when (domain) {
            OsDataDomain.CONTACTS -> {
                registerContactsObserverIfNeeded()
                // Dispatch off the JNA-attached Rust callback thread so syncNativeContacts()
                // does not re-enter PlatformHost callbacks on a native thread JNA will detach.
                SubverseRuntime.ioScope.launch { syncContactsNow() }
            }
            OsDataDomain.CALENDAR -> {
                registerCalendarObserverIfNeeded()
                // Dispatch off the JNA-attached Rust callback thread so syncNativeCalendar()
                // does not re-enter PlatformHost callbacks on a native thread JNA will detach.
                SubverseRuntime.ioScope.launch { syncCalendarNow() }
            }
            OsDataDomain.LOCATION -> {
                startLocationUpdatesIfNeeded()
            }
        }
        return true
    }

    fun stopOsDomain(domain: OsDataDomain) {
        if (domain == OsDataDomain.LOCATION) {
            stopLocationUpdates()
        }
    }

    fun refreshActiveDomains() {
        SubverseRuntime.ioScope.launch {
            if (contactsObserverRegistered && osPermissionStatus(OsDataDomain.CONTACTS) == OsPermissionStatus.GRANTED) {
                syncContactsNow()
            }
            if (calendarObserverRegistered && osPermissionStatus(OsDataDomain.CALENDAR) == OsPermissionStatus.GRANTED) {
                syncCalendarNow()
            }
        }
    }

    private fun requestPermissionBlocking(domain: OsDataDomain): Boolean {
        val requester = permissionRequester ?: return false
        val perms = when (domain) {
            OsDataDomain.CONTACTS -> arrayOf(Manifest.permission.READ_CONTACTS)
            OsDataDomain.CALENDAR -> arrayOf(Manifest.permission.READ_CALENDAR)
            OsDataDomain.LOCATION -> arrayOf(
                Manifest.permission.ACCESS_FINE_LOCATION,
                Manifest.permission.ACCESS_COARSE_LOCATION
            )
        }
        val deferred = CompletableDeferred<Boolean>()
        synchronized(permLock) {
            when (domain) {
                OsDataDomain.CONTACTS -> {
                    pendingContactsDeferred?.complete(false)
                    pendingContactsDeferred = deferred
                }
                OsDataDomain.CALENDAR -> {
                    pendingCalendarDeferred?.complete(false)
                    pendingCalendarDeferred = deferred
                }
                OsDataDomain.LOCATION -> {
                    pendingLocationDeferred?.complete(false)
                    pendingLocationDeferred = deferred
                }
            }
        }
        return runBlocking {
            withContext(Dispatchers.Main) {
                requester(perms)
            }
            withTimeoutOrNull(45_000L) { deferred.await() } ?: false
        }
    }

    @Suppress("MissingPermission")
    private fun startLocationUpdatesIfNeeded() {
        if (!hasAnyLocationPermission()) return
        val lm = appContext.getSystemService(Context.LOCATION_SERVICE) as? LocationManager ?: return

        // 1. Seed with freshest recent last-known fix (< 5 min old) if available.
        val nowMs = System.currentTimeMillis()
        val candidateProviders = buildList {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                add(LocationManager.FUSED_PROVIDER)
            }
            add(LocationManager.GPS_PROVIDER)
            add(LocationManager.NETWORK_PROVIDER)
            add(LocationManager.PASSIVE_PROVIDER)
        }
        val bestLast = candidateProviders
            .mapNotNull { p -> runCatching { lm.getLastKnownLocation(p) }.getOrNull() }
            .filter { nowMs - it.time in -60_000L..300_000L }
            .maxByOrNull { it.time }

        if (bestLast != null) {
            val rec = mapAndroidLocation(bestLast)
            SubverseRuntime.ioScope.launch {
                nodeProvider()?.let { n -> runCatching { n.syncNativeLocation(rec) } }
            }
        }

        // 2. Request continuous updates on the main looper until `stopOsDomain(LOCATION)` is called.
        mainHandler.post {
            if (!hasAnyLocationPermission()) return@post
            if (!locationUpdatesRegistered) {
                var anyRegistered = false
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                    runCatching { lm.isProviderEnabled(LocationManager.FUSED_PROVIDER) }.getOrDefault(false)
                ) {
                    runCatching {
                        lm.requestLocationUpdates(
                            LocationManager.FUSED_PROVIDER,
                            1_000L,
                            0f,
                            locationListener,
                            Looper.getMainLooper()
                        )
                        anyRegistered = true
                    }
                }
                for (prov in listOf(LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER)) {
                    if (runCatching { lm.isProviderEnabled(prov) }.getOrDefault(false)) {
                        runCatching {
                            lm.requestLocationUpdates(
                                prov,
                                1_000L,
                                0f,
                                locationListener,
                                Looper.getMainLooper()
                            )
                            anyRegistered = true
                        }
                    }
                }
                locationUpdatesRegistered = anyRegistered
            }
            // If we had no fresh last-known fix (< 60s), also trigger an immediate one-shot request on API 30+.
            if ((bestLast == null || nowMs - bestLast.time > 60_000L) &&
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
            ) {
                val oneShotProv = when {
                    Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                        runCatching { lm.isProviderEnabled(LocationManager.FUSED_PROVIDER) }.getOrDefault(false) ->
                        LocationManager.FUSED_PROVIDER
                    runCatching { lm.isProviderEnabled(LocationManager.NETWORK_PROVIDER) }.getOrDefault(false) ->
                        LocationManager.NETWORK_PROVIDER
                    else -> LocationManager.GPS_PROVIDER
                }
                runCatching {
                    lm.getCurrentLocation(
                        oneShotProv,
                        null,
                        ContextCompat.getMainExecutor(appContext)
                    ) { loc ->
                        if (loc != null) {
                            val rec = mapAndroidLocation(loc)
                            SubverseRuntime.ioScope.launch {
                                nodeProvider()?.let { n -> runCatching { n.syncNativeLocation(rec) } }
                            }
                        }
                    }
                }
            }
        }
    }

    private fun stopLocationUpdates() {
        val lm = appContext.getSystemService(Context.LOCATION_SERVICE) as? LocationManager ?: return
        mainHandler.post {
            runCatching { lm.removeUpdates(locationListener) }
            locationUpdatesRegistered = false
        }
    }

    private fun mapAndroidLocation(loc: Location): NativeLocationRecord {
        val bundle = loc.extras
        val satellites = bundle?.takeIf { it.containsKey("satellites") }
            ?.getInt("satellites", -1)
            ?.takeIf { it >= 0 }
        val netType = bundle?.getString("networkLocationType")?.trim()?.takeIf { it.isNotEmpty() }
        val floor = (bundle?.get("floor") as? Number)?.toInt()
            ?: (bundle?.get("levelNumber") as? Number)?.toInt()

        val extras = ArrayList<NativeLocationExtra>()
        if (bundle != null) {
            for (k in bundle.keySet()) {
                if (k.isNullOrBlank() || k == "satellites" || k == "networkLocationType" || k == "floor" || k == "levelNumber") {
                    continue
                }
                val cleanKey = "android_${k.trim().replace(' ', '_')}"
                @Suppress("DEPRECATION")
                val v = bundle.get(k) ?: continue
                when (v) {
                    is Boolean -> extras.add(
                        NativeLocationExtra(cleanKey, null, null, null, v)
                    )
                    is Int -> extras.add(
                        NativeLocationExtra(cleanKey, null, null, v.toLong(), null)
                    )
                    is Long -> extras.add(
                        NativeLocationExtra(cleanKey, null, null, v, null)
                    )
                    is Float -> if (v.isFinite()) extras.add(
                        NativeLocationExtra(cleanKey, null, v.toDouble(), null, null)
                    )
                    is Double -> if (v.isFinite()) extras.add(
                        NativeLocationExtra(cleanKey, null, v, null, null)
                    )
                    is String -> if (v.isNotBlank()) extras.add(
                        NativeLocationExtra(cleanKey, v.trim(), null, null, null)
                    )
                }
            }
        }

        val isMock = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            loc.isMock
        } else {
            @Suppress("DEPRECATION")
            loc.isFromMockProvider
        }

        val mslAlt = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && loc.hasMslAltitude()) {
            loc.mslAltitudeMeters
        } else {
            null
        }
        val mslAltAcc = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && loc.hasMslAltitudeAccuracy()) {
            loc.mslAltitudeAccuracyMeters.toDouble()
        } else {
            null
        }
        val ertUnc = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && loc.hasElapsedRealtimeUncertaintyNanos()) {
            loc.elapsedRealtimeUncertaintyNanos
        } else {
            null
        }

        return NativeLocationRecord(
            lat = loc.latitude,
            lon = loc.longitude,
            timestampMs = loc.time,
            accuracyM = if (loc.hasAccuracy()) loc.accuracy.toDouble() else null,
            altitudeM = if (loc.hasAltitude()) loc.altitude else null,
            verticalAccuracyM = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && loc.hasVerticalAccuracy()) {
                loc.verticalAccuracyMeters.toDouble()
            } else {
                null
            },
            speedMps = if (loc.hasSpeed()) loc.speed.toDouble() else null,
            speedAccuracyMps = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && loc.hasSpeedAccuracy()) {
                loc.speedAccuracyMetersPerSecond.toDouble()
            } else {
                null
            },
            headingDeg = if (loc.hasBearing()) loc.bearing.toDouble() else null,
            headingAccuracyDeg = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && loc.hasBearingAccuracy()) {
                loc.bearingAccuracyDegrees.toDouble()
            } else {
                null
            },
            floor = floor,
            provider = loc.provider?.trim()?.takeIf { it.isNotEmpty() },
            isMock = isMock,
            mslAltitudeM = mslAlt,
            mslAltitudeAccuracyM = mslAltAcc,
            elapsedRealtimeNs = loc.elapsedRealtimeNanos,
            elapsedRealtimeUncertaintyNs = ertUnc,
            satellites = satellites,
            networkLocationType = netType,
            ellipsoidalAltitudeM = null,
            isProducedByAccessory = null,
            description = null,
            extras = extras
        )
    }

    private fun registerContactsObserverIfNeeded() {
        if (contactsObserverRegistered) return
        runCatching {
            appContext.contentResolver.registerContentObserver(
                ContactsContract.Contacts.CONTENT_URI,
                true,
                contactsObserver
            )
            contactsObserverRegistered = true
        }
    }

    private fun registerCalendarObserverIfNeeded() {
        if (calendarObserverRegistered) return
        runCatching {
            appContext.contentResolver.registerContentObserver(
                CalendarContract.Events.CONTENT_URI,
                true,
                calendarObserver
            )
            calendarObserverRegistered = true
        }
    }

    fun syncContactsNow() {
        val node = nodeProvider() ?: return
        if (osPermissionStatus(OsDataDomain.CONTACTS) != OsPermissionStatus.GRANTED) return
        val records = runCatching { readNativeContacts() }.getOrElse { return }
        runCatching { node.syncNativeContacts(records) }
    }

    fun syncCalendarNow() {
        val node = nodeProvider() ?: return
        if (osPermissionStatus(OsDataDomain.CALENDAR) != OsPermissionStatus.GRANTED) return
        val (calendars, events) = runCatching { readNativeCalendar() }.getOrElse { return }
        runCatching { node.syncNativeCalendar(calendars, events) }
    }

    private fun readNativeContacts(): List<NativeContactRecord> {
        val resolver = appContext.contentResolver
        val groupTitles = HashMap<Long, String>()
        resolver.query(
            ContactsContract.Groups.CONTENT_URI,
            arrayOf(ContactsContract.Groups._ID, ContactsContract.Groups.TITLE),
            "${ContactsContract.Groups.DELETED} = 0",
            null,
            null
        )?.use { c ->
            val idIdx = c.getColumnIndex(ContactsContract.Groups._ID)
            val titleIdx = c.getColumnIndex(ContactsContract.Groups.TITLE)
            while (c.moveToNext()) {
                if (idIdx >= 0 && titleIdx >= 0) {
                    val title = c.getString(titleIdx)?.trim().orEmpty()
                    if (title.isNotEmpty()) groupTitles[c.getLong(idIdx)] = title
                }
            }
        }

        class MutableContact(val sourceId: String, var fullName: String) {
            var firstName: String = ""
            var lastName: String = ""
            var organization: String = ""
            var notes: String = ""
            val groups = LinkedHashSet<String>()
            val phones = ArrayList<NativePhoneField>()
            val emails = ArrayList<NativeEmailField>()
            val addresses = ArrayList<NativePostalAddress>()
        }

        val byId = LinkedHashMap<Long, MutableContact>()
        resolver.query(
            ContactsContract.Contacts.CONTENT_URI,
            arrayOf(
                ContactsContract.Contacts._ID,
                ContactsContract.Contacts.DISPLAY_NAME_PRIMARY
            ),
            null,
            null,
            null
        )?.use { c ->
            val idIdx = c.getColumnIndex(ContactsContract.Contacts._ID)
            val nameIdx = c.getColumnIndex(ContactsContract.Contacts.DISPLAY_NAME_PRIMARY)
            while (c.moveToNext()) {
                if (idIdx < 0) continue
                val id = c.getLong(idIdx)
                val name = if (nameIdx >= 0) c.getString(nameIdx)?.trim().orEmpty() else ""
                byId[id] = MutableContact(sourceId = "android_contact_$id", fullName = name)
            }
        }

        val projection = arrayOf(
            ContactsContract.Data.CONTACT_ID,
            ContactsContract.Data.MIMETYPE,
            ContactsContract.Data.DATA1,
            ContactsContract.Data.DATA2,
            ContactsContract.Data.DATA3,
            ContactsContract.Data.DATA4,
            ContactsContract.Data.DATA7,
            ContactsContract.Data.DATA8,
            ContactsContract.Data.DATA9,
            ContactsContract.Data.DATA10
        )
        resolver.query(
            ContactsContract.Data.CONTENT_URI,
            projection,
            null,
            null,
            null
        )?.use { c ->
            val idIdx = c.getColumnIndex(ContactsContract.Data.CONTACT_ID)
            val mimeIdx = c.getColumnIndex(ContactsContract.Data.MIMETYPE)
            val d1Idx = c.getColumnIndex(ContactsContract.Data.DATA1)
            val d2Idx = c.getColumnIndex(ContactsContract.Data.DATA2)
            val d3Idx = c.getColumnIndex(ContactsContract.Data.DATA3)
            val d4Idx = c.getColumnIndex(ContactsContract.Data.DATA4)
            val d7Idx = c.getColumnIndex(ContactsContract.Data.DATA7)
            val d8Idx = c.getColumnIndex(ContactsContract.Data.DATA8)
            val d9Idx = c.getColumnIndex(ContactsContract.Data.DATA9)
            val d10Idx = c.getColumnIndex(ContactsContract.Data.DATA10)

            while (c.moveToNext()) {
                if (idIdx < 0 || mimeIdx < 0) continue
                val mc = byId[c.getLong(idIdx)] ?: continue
                val mime = c.getString(mimeIdx) ?: continue
                val d1 = if (d1Idx >= 0) c.getString(d1Idx)?.trim().orEmpty() else ""
                val d2 = if (d2Idx >= 0) c.getString(d2Idx)?.trim().orEmpty() else ""
                val d3 = if (d3Idx >= 0) c.getString(d3Idx)?.trim().orEmpty() else ""
                when (mime) {
                    CommonDataKinds.StructuredName.CONTENT_ITEM_TYPE -> {
                        if (mc.firstName.isEmpty()) mc.firstName = d2
                        if (mc.lastName.isEmpty()) mc.lastName = d3
                        if (mc.fullName.isEmpty() && d1.isNotEmpty()) mc.fullName = d1
                    }
                    CommonDataKinds.Phone.CONTENT_ITEM_TYPE -> {
                        if (d1.isNotEmpty()) {
                            val typeInt = d2.toIntOrNull() ?: CommonDataKinds.Phone.TYPE_OTHER
                            val label = when (typeInt) {
                                CommonDataKinds.Phone.TYPE_MOBILE -> "mobile"
                                CommonDataKinds.Phone.TYPE_HOME -> "home"
                                CommonDataKinds.Phone.TYPE_WORK -> "work"
                                else -> d3.lowercase().ifBlank { "other" }
                            }
                            if (mc.phones.none { it.number == d1 }) {
                                mc.phones.add(NativePhoneField(label = label, number = d1))
                            }
                        }
                    }
                    CommonDataKinds.Email.CONTENT_ITEM_TYPE -> {
                        val em = d1.lowercase()
                        if (em.contains('@') && mc.emails.none { it.address == em }) {
                            val typeInt = d2.toIntOrNull() ?: CommonDataKinds.Email.TYPE_OTHER
                            val label = when (typeInt) {
                                CommonDataKinds.Email.TYPE_HOME -> "home"
                                CommonDataKinds.Email.TYPE_WORK -> "work"
                                else -> d3.lowercase().ifBlank { "other" }
                            }
                            mc.emails.add(NativeEmailField(label = label, address = em))
                        }
                    }
                    CommonDataKinds.Organization.CONTENT_ITEM_TYPE -> {
                        if (mc.organization.isEmpty() && d1.isNotEmpty()) {
                            mc.organization = d1
                        }
                    }
                    CommonDataKinds.Note.CONTENT_ITEM_TYPE -> {
                        if (mc.notes.isEmpty() && d1.isNotEmpty()) {
                            mc.notes = d1
                        }
                    }
                    CommonDataKinds.StructuredPostal.CONTENT_ITEM_TYPE -> {
                        val street = if (d4Idx >= 0) c.getString(d4Idx)?.trim().orEmpty() else ""
                        val city = if (d7Idx >= 0) c.getString(d7Idx)?.trim().orEmpty() else ""
                        val region = if (d8Idx >= 0) c.getString(d8Idx)?.trim().orEmpty() else ""
                        val postcode = if (d9Idx >= 0) c.getString(d9Idx)?.trim().orEmpty() else ""
                        val country = if (d10Idx >= 0) c.getString(d10Idx)?.trim().orEmpty() else ""
                        if (street.isNotEmpty() || city.isNotEmpty()) {
                            val typeInt = d2.toIntOrNull() ?: CommonDataKinds.StructuredPostal.TYPE_HOME
                            val label = when (typeInt) {
                                CommonDataKinds.StructuredPostal.TYPE_WORK -> "work"
                                CommonDataKinds.StructuredPostal.TYPE_HOME -> "home"
                                else -> d3.lowercase().ifBlank { "other" }
                            }
                            mc.addresses.add(
                                NativePostalAddress(
                                    label = label,
                                    street = street,
                                    city = city,
                                    region = region,
                                    postalCode = postcode,
                                    country = country
                                )
                            )
                        }
                    }
                    CommonDataKinds.GroupMembership.CONTENT_ITEM_TYPE -> {
                        val gid = d1.toLongOrNull()
                        if (gid != null) {
                            groupTitles[gid]?.let { mc.groups.add(it) }
                        }
                    }
                }
            }
        }

        return byId.values
            .filter { it.fullName.isNotEmpty() || it.phones.isNotEmpty() || it.emails.isNotEmpty() }
            .map { mc ->
                NativeContactRecord(
                    sourceId = mc.sourceId,
                    fullName = mc.fullName,
                    firstName = mc.firstName,
                    lastName = mc.lastName,
                    organization = mc.organization,
                    notes = mc.notes,
                    groups = mc.groups.toList(),
                    phones = mc.phones,
                    emails = mc.emails,
                    addresses = mc.addresses
                )
            }
    }

    private fun readNativeCalendar(): Pair<List<NativeCalendarRecord>, List<NativeCalendarEventRecord>> {
        val resolver = appContext.contentResolver
        val calendars = ArrayList<NativeCalendarRecord>()
        val calNames = HashMap<Long, String>()

        resolver.query(
            CalendarContract.Calendars.CONTENT_URI,
            arrayOf(
                CalendarContract.Calendars._ID,
                CalendarContract.Calendars.CALENDAR_DISPLAY_NAME,
                CalendarContract.Calendars.CALENDAR_COLOR,
                CalendarContract.Calendars.IS_PRIMARY
            ),
            "${CalendarContract.Calendars.DELETED} = 0",
            null,
            null
        )?.use { c ->
            val idIdx = c.getColumnIndex(CalendarContract.Calendars._ID)
            val nameIdx = c.getColumnIndex(CalendarContract.Calendars.CALENDAR_DISPLAY_NAME)
            val colorIdx = c.getColumnIndex(CalendarContract.Calendars.CALENDAR_COLOR)
            val primaryIdx = c.getColumnIndex(CalendarContract.Calendars.IS_PRIMARY)
            while (c.moveToNext()) {
                if (idIdx < 0) continue
                val id = c.getLong(idIdx)
                val name = if (nameIdx >= 0) c.getString(nameIdx)?.trim().orEmpty() else "Calendar"
                val color = if (colorIdx >= 0 && !c.isNull(colorIdx)) {
                    String.format("#%06X", 0xFFFFFF and c.getInt(colorIdx))
                } else {
                    null
                }
                val isPrimary = primaryIdx >= 0 && c.getInt(primaryIdx) != 0
                calNames[id] = name.ifBlank { "Calendar" }
                calendars.add(
                    NativeCalendarRecord(
                        sourceId = "android_cal_$id",
                        name = calNames[id]!!,
                        color = color,
                        isPrimary = isPrimary,
                        description = ""
                    )
                )
            }
        }

        val attendeesByEvent = HashMap<Long, ArrayList<NativeAttendeeField>>()
        resolver.query(
            CalendarContract.Attendees.CONTENT_URI,
            arrayOf(
                CalendarContract.Attendees.EVENT_ID,
                CalendarContract.Attendees.ATTENDEE_NAME,
                CalendarContract.Attendees.ATTENDEE_EMAIL,
                CalendarContract.Attendees.ATTENDEE_STATUS,
                CalendarContract.Attendees.ATTENDEE_RELATIONSHIP
            ),
            null,
            null,
            null
        )?.use { c ->
            val eidIdx = c.getColumnIndex(CalendarContract.Attendees.EVENT_ID)
            val nameIdx = c.getColumnIndex(CalendarContract.Attendees.ATTENDEE_NAME)
            val emailIdx = c.getColumnIndex(CalendarContract.Attendees.ATTENDEE_EMAIL)
            val statusIdx = c.getColumnIndex(CalendarContract.Attendees.ATTENDEE_STATUS)
            val relIdx = c.getColumnIndex(CalendarContract.Attendees.ATTENDEE_RELATIONSHIP)
            while (c.moveToNext()) {
                if (eidIdx < 0) continue
                val eid = c.getLong(eidIdx)
                val name = if (nameIdx >= 0) c.getString(nameIdx)?.trim().orEmpty() else ""
                val email = if (emailIdx >= 0) c.getString(emailIdx)?.trim()?.lowercase().orEmpty() else ""
                if (name.isEmpty() && email.isEmpty()) continue
                val status = when (if (statusIdx >= 0) c.getInt(statusIdx) else 0) {
                    CalendarContract.Attendees.ATTENDEE_STATUS_ACCEPTED -> "ACCEPTED"
                    CalendarContract.Attendees.ATTENDEE_STATUS_DECLINED -> "DECLINED"
                    CalendarContract.Attendees.ATTENDEE_STATUS_TENTATIVE -> "TENTATIVE"
                    else -> "NEEDS-ACTION"
                }
                val isOrg = relIdx >= 0 &&
                    c.getInt(relIdx) == CalendarContract.Attendees.RELATIONSHIP_ORGANIZER
                attendeesByEvent.getOrPut(eid) { ArrayList() }.add(
                    NativeAttendeeField(
                        name = name,
                        email = email,
                        status = status,
                        isOrganizer = isOrg
                    )
                )
            }
        }

        val remindersByEvent = HashMap<Long, ArrayList<UInt>>()
        resolver.query(
            CalendarContract.Reminders.CONTENT_URI,
            arrayOf(
                CalendarContract.Reminders.EVENT_ID,
                CalendarContract.Reminders.MINUTES
            ),
            null,
            null,
            null
        )?.use { c ->
            val eidIdx = c.getColumnIndex(CalendarContract.Reminders.EVENT_ID)
            val minsIdx = c.getColumnIndex(CalendarContract.Reminders.MINUTES)
            while (c.moveToNext()) {
                if (eidIdx < 0 || minsIdx < 0) continue
                val eid = c.getLong(eidIdx)
                val mins = c.getInt(minsIdx)
                if (mins >= 0) {
                    val list = remindersByEvent.getOrPut(eid) { ArrayList() }
                    val mu = mins.toUInt()
                    if (!list.contains(mu)) list.add(mu)
                }
            }
        }

        val cutoffMs = System.currentTimeMillis() - 365L * 24L * 3600L * 1000L
        val events = ArrayList<NativeCalendarEventRecord>()
        resolver.query(
            CalendarContract.Events.CONTENT_URI,
            arrayOf(
                CalendarContract.Events._ID,
                CalendarContract.Events.CALENDAR_ID,
                CalendarContract.Events.TITLE,
                CalendarContract.Events.DESCRIPTION,
                CalendarContract.Events.EVENT_LOCATION,
                CalendarContract.Events.STATUS,
                CalendarContract.Events.ALL_DAY,
                CalendarContract.Events.DTSTART,
                CalendarContract.Events.DTEND,
                CalendarContract.Events.RRULE,
                CalendarContract.Events.ORGANIZER
            ),
            "${CalendarContract.Events.DELETED} = 0 AND (${CalendarContract.Events.DTSTART} >= ? OR ${CalendarContract.Events.RRULE} IS NOT NULL)",
            arrayOf(cutoffMs.toString()),
            "${CalendarContract.Events.DTSTART} ASC"
        )?.use { c ->
            val idIdx = c.getColumnIndex(CalendarContract.Events._ID)
            val calIdIdx = c.getColumnIndex(CalendarContract.Events.CALENDAR_ID)
            val titleIdx = c.getColumnIndex(CalendarContract.Events.TITLE)
            val descIdx = c.getColumnIndex(CalendarContract.Events.DESCRIPTION)
            val locIdx = c.getColumnIndex(CalendarContract.Events.EVENT_LOCATION)
            val statusIdx = c.getColumnIndex(CalendarContract.Events.STATUS)
            val allDayIdx = c.getColumnIndex(CalendarContract.Events.ALL_DAY)
            val startIdx = c.getColumnIndex(CalendarContract.Events.DTSTART)
            val endIdx = c.getColumnIndex(CalendarContract.Events.DTEND)
            val rruleIdx = c.getColumnIndex(CalendarContract.Events.RRULE)
            val orgIdx = c.getColumnIndex(CalendarContract.Events.ORGANIZER)

            while (c.moveToNext()) {
                if (idIdx < 0) continue
                val eid = c.getLong(idIdx)
                val cid = if (calIdIdx >= 0) c.getLong(calIdIdx) else 0L
                val title = if (titleIdx >= 0) c.getString(titleIdx)?.trim().orEmpty() else ""
                val desc = if (descIdx >= 0) c.getString(descIdx)?.trim().orEmpty() else ""
                val loc = if (locIdx >= 0) c.getString(locIdx)?.trim().orEmpty() else ""
                val status = when (if (statusIdx >= 0) c.getInt(statusIdx) else 1) {
                    CalendarContract.Events.STATUS_CANCELED -> "CANCELLED"
                    CalendarContract.Events.STATUS_TENTATIVE -> "TENTATIVE"
                    else -> "CONFIRMED"
                }
                val isAllDay = allDayIdx >= 0 && c.getInt(allDayIdx) != 0
                val startMs = if (startIdx >= 0 && !c.isNull(startIdx)) c.getLong(startIdx) else 0L
                val endMs = if (endIdx >= 0 && !c.isNull(endIdx)) c.getLong(endIdx) else null
                val rrule = if (rruleIdx >= 0) c.getString(rruleIdx)?.trim()?.takeIf { it.isNotEmpty() } else null
                val orgEmail = if (orgIdx >= 0) c.getString(orgIdx)?.trim()?.lowercase().orEmpty() else ""
                val allAtt = attendeesByEvent[eid].orEmpty()
                val organizer = allAtt.firstOrNull { it.isOrganizer }
                    ?: orgEmail.takeIf { it.contains('@') }?.let {
                        NativeAttendeeField(name = "", email = it, status = "ACCEPTED", isOrganizer = true)
                    }
                val attendees = allAtt.filter { !it.isOrganizer }

                events.add(
                    NativeCalendarEventRecord(
                        sourceId = "android_event_$eid",
                        calendarSourceId = "android_cal_$cid",
                        calendarName = calNames[cid] ?: "Calendar",
                        title = title.ifBlank { "Untitled Event" },
                        description = desc,
                        location = loc,
                        url = "",
                        status = status,
                        isAllDay = isAllDay,
                        startEpochMs = startMs,
                        endEpochMs = endMs,
                        rrule = rrule,
                        reminderMinutes = remindersByEvent[eid].orEmpty(),
                        organizer = organizer,
                        attendees = attendees
                    )
                )
            }
        }

        return calendars to events
    }

    fun presentNativeAddContact(contact: NativeContactRecord): Boolean {
        return runCatching {
            val intent = Intent(Intent.ACTION_INSERT, ContactsContract.Contacts.CONTENT_URI).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                if (contact.fullName.isNotBlank()) {
                    putExtra(ContactsContract.Intents.Insert.NAME, contact.fullName)
                }
                if (contact.organization.isNotBlank()) {
                    putExtra(ContactsContract.Intents.Insert.COMPANY, contact.organization)
                }
                if (contact.notes.isNotBlank()) {
                    putExtra(ContactsContract.Intents.Insert.NOTES, contact.notes)
                }
                val dataRows = ArrayList<ContentValues>()
                contact.phones.forEach { p ->
                    if (p.number.isNotBlank()) {
                        dataRows.add(
                            ContentValues().apply {
                                put(ContactsContract.Data.MIMETYPE, CommonDataKinds.Phone.CONTENT_ITEM_TYPE)
                                put(CommonDataKinds.Phone.NUMBER, p.number)
                                put(
                                    CommonDataKinds.Phone.TYPE,
                                    when (p.label.lowercase()) {
                                        "work" -> CommonDataKinds.Phone.TYPE_WORK
                                        "home" -> CommonDataKinds.Phone.TYPE_HOME
                                        else -> CommonDataKinds.Phone.TYPE_MOBILE
                                    }
                                )
                            }
                        )
                    }
                }
                contact.emails.forEach { e ->
                    if (e.address.isNotBlank()) {
                        dataRows.add(
                            ContentValues().apply {
                                put(ContactsContract.Data.MIMETYPE, CommonDataKinds.Email.CONTENT_ITEM_TYPE)
                                put(CommonDataKinds.Email.ADDRESS, e.address)
                                put(
                                    CommonDataKinds.Email.TYPE,
                                    when (e.label.lowercase()) {
                                        "work" -> CommonDataKinds.Email.TYPE_WORK
                                        else -> CommonDataKinds.Email.TYPE_HOME
                                    }
                                )
                            }
                        )
                    }
                }
                contact.addresses.forEach { a ->
                    if (a.street.isNotBlank() || a.city.isNotBlank()) {
                        dataRows.add(
                            ContentValues().apply {
                                put(ContactsContract.Data.MIMETYPE, CommonDataKinds.StructuredPostal.CONTENT_ITEM_TYPE)
                                put(CommonDataKinds.StructuredPostal.STREET, a.street)
                                put(CommonDataKinds.StructuredPostal.CITY, a.city)
                                put(CommonDataKinds.StructuredPostal.REGION, a.region)
                                put(CommonDataKinds.StructuredPostal.POSTCODE, a.postalCode)
                                put(CommonDataKinds.StructuredPostal.COUNTRY, a.country)
                                put(
                                    CommonDataKinds.StructuredPostal.TYPE,
                                    when (a.label.lowercase()) {
                                        "work" -> CommonDataKinds.StructuredPostal.TYPE_WORK
                                        else -> CommonDataKinds.StructuredPostal.TYPE_HOME
                                    }
                                )
                            }
                        )
                    }
                }
                if (dataRows.isNotEmpty()) {
                    putParcelableArrayListExtra(ContactsContract.Intents.Insert.DATA, dataRows)
                }
            }
            appContext.startActivity(intent)
            true
        }.getOrDefault(false)
    }

    fun presentNativeAddCalendarEvent(event: NativeCalendarEventRecord): Boolean {
        return runCatching {
            val intent = Intent(Intent.ACTION_INSERT, CalendarContract.Events.CONTENT_URI).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                putExtra(CalendarContract.Events.TITLE, event.title)
                if (event.description.isNotBlank()) {
                    putExtra(CalendarContract.Events.DESCRIPTION, event.description)
                }
                if (event.location.isNotBlank()) {
                    putExtra(CalendarContract.Events.EVENT_LOCATION, event.location)
                }
                if (event.startEpochMs != 0L) {
                    putExtra(CalendarContract.EXTRA_EVENT_BEGIN_TIME, event.startEpochMs)
                }
                if (event.endEpochMs != null) {
                    putExtra(CalendarContract.EXTRA_EVENT_END_TIME, event.endEpochMs)
                }
                putExtra(CalendarContract.EXTRA_EVENT_ALL_DAY, event.isAllDay)
                event.rrule?.takeIf { it.isNotBlank() }?.let {
                    putExtra(CalendarContract.Events.RRULE, it.removePrefix("RRULE:"))
                }
                val attendeeEmails = event.attendees
                    .mapNotNull { it.email.trim().takeIf { em -> em.contains('@') } }
                    .distinct()
                if (attendeeEmails.isNotEmpty()) {
                    putExtra(Intent.EXTRA_EMAIL, attendeeEmails.joinToString(","))
                }
            }
            appContext.startActivity(intent)
            true
        }.getOrDefault(false)
    }
}
