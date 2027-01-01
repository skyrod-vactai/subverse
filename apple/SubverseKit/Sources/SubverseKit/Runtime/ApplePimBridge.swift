import Contacts
import CoreLocation
import EventKit
import Foundation
@preconcurrency import SubverseCoreFFI

#if os(iOS)
import ContactsUI
import EventKitUI
import UIKit
#elseif os(macOS)
import AppKit
#endif

/// Universal Apple Contacts (`CNContactStore`) & Calendar (`EKEventStore`) bridge for `OsPimHub`
/// across both macOS and iOS/iPadOS.
/// Only accesses native stores after the user enables `battery_contacts` / `battery_calendar`
/// or evaluates `node [os contacts/calendar]`.
public final class ApplePimBridge: NSObject, @unchecked Sendable {
    public static let shared = ApplePimBridge()

    private lazy var contactStore = CNContactStore()
    private lazy var eventStore = EKEventStore()
    private let stateQueue = DispatchQueue(label: "org.skyrod.subverse.apple-pim", qos: .utility)

    private var contactsObserverToken: NSObjectProtocol?
    private var calendarObserverToken: NSObjectProtocol?
    private var contactsDebounceWork: DispatchWorkItem?
    private var calendarDebounceWork: DispatchWorkItem?
    private weak var activeNode: SubverseNode?

    private var locationManager: CLLocationManager?
    private var pendingLocationAuthSem: DispatchSemaphore?
    private var locationUpdating: Bool = false

    private override init() {
        super.init()
    }

    public func attach(node: SubverseNode?) {
        stateQueue.sync {
            self.activeNode = node
        }
    }

    // MARK: - PlatformHost PIM Methods

    public func osPermissionStatus(domain: OsDataDomain) -> OsPermissionStatus {
        switch domain {
        case .contacts:
            switch CNContactStore.authorizationStatus(for: .contacts) {
            case .authorized:
                return .granted
            case .notDetermined:
                return .notDetermined
            case .denied, .restricted:
                return .denied
            #if os(iOS)
            case .limited:
                return .granted
            #endif
            @unknown default:
                return .denied
            }
        case .calendar:
            switch EKEventStore.authorizationStatus(for: .event) {
            case .fullAccess, .authorized:
                return .granted
            case .notDetermined:
                return .notDetermined
            case .writeOnly, .denied, .restricted:
                return .denied
            @unknown default:
                return .denied
            }
        case .location:
            return Self.mapLocationAuthStatus(currentLocationAuthStatus())
        }
    }

    public func ensureOsDomainStarted(domain: OsDataDomain, node: SubverseNode?) -> Bool {
        if let node {
            attach(node: node)
        }
        var status = osPermissionStatus(domain: domain)
        if status == .notDetermined {
            let granted = requestPermissionBlocking(domain: domain)
            status = granted ? .granted : osPermissionStatus(domain: domain)
        }
        guard status == .granted else {
            return false
        }

        let resolvedNode = node ?? stateQueue.sync { activeNode }
        switch domain {
        case .contacts:
            registerContactsObserverIfNeeded()
            syncContactsNow(node: resolvedNode)
        case .calendar:
            registerCalendarObserverIfNeeded()
            syncCalendarNow(node: resolvedNode)
        case .location:
            startLocationUpdates(node: resolvedNode)
        }
        return true
    }

    public func stopOsDomain(domain: OsDataDomain) {
        if domain == .location {
            stopLocationUpdates()
        }
    }

    public func presentNativeAddContact(_ contact: NativeContactRecord) -> Bool {
        #if os(iOS)
        DispatchQueue.main.async {
            guard let presenter = Self.topViewController() else { return }
            let mutable = Self.makeMutableContact(from: contact)
            let vc = CNContactViewController(forUnknownContact: mutable)
            vc.contactStore = self.contactStore
            vc.delegate = self
            vc.navigationItem.leftBarButtonItem = UIBarButtonItem(
                barButtonSystemItem: .cancel,
                target: self,
                action: #selector(self.dismissPresentedSheet)
            )
            let nav = UINavigationController(rootViewController: vc)
            presenter.present(nav, animated: true)
        }
        return true
        #elseif os(macOS)
        let mutable = Self.makeMutableContact(from: contact)
        guard let vcfData = try? CNContactVCardSerialization.data(with: [mutable]) else {
            return false
        }
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("subverse_contact_\(UUID().uuidString.prefix(8)).vcf")
        do {
            try vcfData.write(to: tempURL, options: .atomic)
            return NSWorkspace.shared.open(tempURL)
        } catch {
            return false
        }
        #else
        return false
        #endif
    }

    public func presentNativeAddCalendarEvent(_ event: NativeCalendarEventRecord) -> Bool {
        #if os(iOS)
        DispatchQueue.main.async {
            guard let presenter = Self.topViewController() else { return }
            let ekEvent = EKEvent(eventStore: self.eventStore)
            ekEvent.title = event.title
            ekEvent.notes = event.description
            ekEvent.location = event.location
            if !event.url.isEmpty, let url = URL(string: event.url) {
                ekEvent.url = url
            }
            ekEvent.isAllDay = event.isAllDay
            ekEvent.startDate = event.startEpochMs != 0
                ? Date(timeIntervalSince1970: Double(event.startEpochMs) / 1000.0)
                : Date()
            if let endMs = event.endEpochMs {
                ekEvent.endDate = Date(timeIntervalSince1970: Double(endMs) / 1000.0)
            } else {
                ekEvent.endDate = ekEvent.startDate.addingTimeInterval(3600)
            }
            ekEvent.calendar = self.eventStore.defaultCalendarForNewEvents
            for mins in event.reminderMinutes {
                ekEvent.addAlarm(EKAlarm(relativeOffset: -Double(mins) * 60.0))
            }

            let editor = EKEventEditViewController()
            editor.eventStore = self.eventStore
            editor.event = ekEvent
            editor.editViewDelegate = self
            presenter.present(editor, animated: true)
        }
        return true
        #elseif os(macOS)
        let ics = Self.buildSimpleIcs(from: event)
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("subverse_event_\(UUID().uuidString.prefix(8)).ics")
        do {
            try Data(ics.utf8).write(to: tempURL, options: .atomic)
            return NSWorkspace.shared.open(tempURL)
        } catch {
            return false
        }
        #else
        return false
        #endif
    }

    // MARK: - Permissions & Change Observers

    private func requestPermissionBlocking(domain: OsDataDomain) -> Bool {
        let sem = DispatchSemaphore(value: 0)
        final class BoolBox: @unchecked Sendable { var value = false }
        let box = BoolBox()

        switch domain {
        case .contacts:
            contactStore.requestAccess(for: .contacts) { ok, _ in
                box.value = ok
                sem.signal()
            }
        case .calendar:
            eventStore.requestFullAccessToEvents { ok, _ in
                box.value = ok
                sem.signal()
            }
        case .location:
            stateQueue.sync {
                self.pendingLocationAuthSem = sem
            }
            DispatchQueue.main.async { [weak self] in
                guard let self else {
                    sem.signal()
                    return
                }
                let mgr = self.ensureLocationManagerOnMain()
                let cur = Self.mapLocationAuthStatus(mgr.authorizationStatus)
                if cur != .notDetermined {
                    box.value = (cur == .granted)
                    self.stateQueue.sync { self.pendingLocationAuthSem = nil }
                    sem.signal()
                    return
                }
                mgr.requestWhenInUseAuthorization()
            }
            _ = sem.wait(timeout: .now() + 45)
            stateQueue.sync { self.pendingLocationAuthSem = nil }
            return osPermissionStatus(domain: .location) == .granted
        }
        _ = sem.wait(timeout: .now() + 45)
        return box.value
    }

    private func ensureLocationManagerOnMain() -> CLLocationManager {
        if let existing = locationManager {
            return existing
        }
        let mgr = CLLocationManager()
        mgr.desiredAccuracy = kCLLocationAccuracyBest
        mgr.distanceFilter = kCLDistanceFilterNone
        mgr.delegate = self
        locationManager = mgr
        return mgr
    }

    private func currentLocationAuthStatus() -> CLAuthorizationStatus {
        if Thread.isMainThread {
            return ensureLocationManagerOnMain().authorizationStatus
        }
        return DispatchQueue.main.sync {
            ensureLocationManagerOnMain().authorizationStatus
        }
    }

    private static func mapLocationAuthStatus(_ st: CLAuthorizationStatus) -> OsPermissionStatus {
        switch st {
        case .authorizedAlways, .authorizedWhenInUse:
            return .granted
        #if os(macOS)
        case .authorized:
            return .granted
        #endif
        case .notDetermined:
            return .notDetermined
        case .denied, .restricted:
            return .denied
        @unknown default:
            return .denied
        }
    }

    private func startLocationUpdates(node: SubverseNode?) {
        if let node {
            attach(node: node)
        }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            let mgr = self.ensureLocationManagerOnMain()
            guard Self.mapLocationAuthStatus(mgr.authorizationStatus) == .granted else { return }
            if let cached = mgr.location, abs(cached.timestamp.timeIntervalSinceNow) <= 300 {
                let rec = Self.mapCoreLocation(cached)
                self.stateQueue.async { [weak self] in
                    guard let n = self?.activeNode else { return }
                    _ = n.syncNativeLocation(location: rec)
                }
            }
            if !self.locationUpdating {
                self.locationUpdating = true
                mgr.startUpdatingLocation()
            }
        }
    }

    private func stopLocationUpdates() {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.locationManager?.stopUpdatingLocation()
            self.locationUpdating = false
        }
    }

    fileprivate static func mapCoreLocation(_ loc: CLLocation) -> NativeLocationRecord {
        let tsMs = Int64((loc.timestamp.timeIntervalSince1970 * 1000.0).rounded())
        let horizAcc = loc.horizontalAccuracy >= 0 ? loc.horizontalAccuracy : nil
        let vertAcc = loc.verticalAccuracy >= 0 ? loc.verticalAccuracy : nil
        let altM = vertAcc != nil ? loc.altitude : nil
        let ellipAltM = vertAcc != nil ? loc.ellipsoidalAltitude : nil
        let speedMps = loc.speed >= 0 ? loc.speed : nil
        let speedAcc = loc.speedAccuracy >= 0 ? loc.speedAccuracy : nil
        let headingDeg = loc.course >= 0 ? loc.course : nil
        let headingAcc = loc.courseAccuracy >= 0 ? loc.courseAccuracy : nil
        let floorLvl = loc.floor.map { Int32($0.level) }
        let isSim = loc.sourceInformation?.isSimulatedBySoftware
        let isAcc = loc.sourceInformation?.isProducedByAccessory

        return NativeLocationRecord(
            lat: loc.coordinate.latitude,
            lon: loc.coordinate.longitude,
            timestampMs: tsMs,
            accuracyM: horizAcc,
            altitudeM: altM,
            verticalAccuracyM: vertAcc,
            speedMps: speedMps,
            speedAccuracyMps: speedAcc,
            headingDeg: headingDeg,
            headingAccuracyDeg: headingAcc,
            floor: floorLvl,
            provider: "core_location",
            isMock: isSim,
            mslAltitudeM: nil,
            mslAltitudeAccuracyM: nil,
            elapsedRealtimeNs: nil,
            elapsedRealtimeUncertaintyNs: nil,
            satellites: nil,
            networkLocationType: nil,
            ellipsoidalAltitudeM: ellipAltM,
            isProducedByAccessory: isAcc,
            description: nil,
            extras: []
        )
    }

    private func registerContactsObserverIfNeeded() {
        stateQueue.sync {
            guard contactsObserverToken == nil else { return }
            contactsObserverToken = NotificationCenter.default.addObserver(
                forName: .CNContactStoreDidChange,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.scheduleContactsSync()
            }
        }
    }

    private func registerCalendarObserverIfNeeded() {
        stateQueue.sync {
            guard calendarObserverToken == nil else { return }
            calendarObserverToken = NotificationCenter.default.addObserver(
                forName: .EKEventStoreChanged,
                object: eventStore,
                queue: nil
            ) { [weak self] _ in
                self?.scheduleCalendarSync()
            }
        }
    }

    private func scheduleContactsSync() {
        stateQueue.async { [weak self] in
            guard let self else { return }
            self.contactsDebounceWork?.cancel()
            let work = DispatchWorkItem { [weak self] in
                guard let self, let node = self.activeNode else { return }
                self.syncContactsNow(node: node)
            }
            self.contactsDebounceWork = work
            self.stateQueue.asyncAfter(deadline: .now() + .milliseconds(1500), execute: work)
        }
    }

    private func scheduleCalendarSync() {
        stateQueue.async { [weak self] in
            guard let self else { return }
            self.calendarDebounceWork?.cancel()
            let work = DispatchWorkItem { [weak self] in
                guard let self, let node = self.activeNode else { return }
                self.syncCalendarNow(node: node)
            }
            self.calendarDebounceWork = work
            self.stateQueue.asyncAfter(deadline: .now() + .milliseconds(1500), execute: work)
        }
    }

    // MARK: - Store Snapshot Readers

    private func syncContactsNow(node: SubverseNode?) {
        guard let node, osPermissionStatus(domain: .contacts) == .granted else { return }
        let groupsByContact = fetchContactGroupsByIdentifier()
        let keys: [CNKeyDescriptor] = [
            CNContactIdentifierKey as CNKeyDescriptor,
            CNContactGivenNameKey as CNKeyDescriptor,
            CNContactFamilyNameKey as CNKeyDescriptor,
            CNContactOrganizationNameKey as CNKeyDescriptor,
            CNContactPhoneNumbersKey as CNKeyDescriptor,
            CNContactEmailAddressesKey as CNKeyDescriptor,
            CNContactPostalAddressesKey as CNKeyDescriptor,
            CNContactFormatter.descriptorForRequiredKeys(for: .fullName)
        ]

        var records: [NativeContactRecord] = []
        let request = CNContactFetchRequest(keysToFetch: keys)
        try? contactStore.enumerateContacts(with: request) { contact, _ in
            let fullName = CNContactFormatter.string(from: contact, style: .fullName)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
                ?? "\(contact.givenName) \(contact.familyName)".trimmingCharacters(in: .whitespacesAndNewlines)

            let phones = contact.phoneNumbers.map { lv in
                NativePhoneField(label: Self.cleanLabel(lv.label), number: lv.value.stringValue)
            }
            let emails = contact.emailAddresses.map { lv in
                NativeEmailField(
                    label: Self.cleanLabel(lv.label),
                    address: (lv.value as String).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                )
            }
            let addresses = contact.postalAddresses.map { lv in
                let pa = lv.value
                return NativePostalAddress(
                    label: Self.cleanLabel(lv.label),
                    street: pa.street,
                    city: pa.city,
                    region: pa.state,
                    postalCode: pa.postalCode,
                    country: pa.country
                )
            }

            if !fullName.isEmpty || !phones.isEmpty || !emails.isEmpty {
                records.append(
                    NativeContactRecord(
                        sourceId: "apple_contact_\(contact.identifier)",
                        fullName: fullName,
                        firstName: contact.givenName,
                        lastName: contact.familyName,
                        organization: contact.organizationName,
                        notes: "",
                        groups: groupsByContact[contact.identifier] ?? [],
                        phones: phones,
                        emails: emails,
                        addresses: addresses
                    )
                )
            }
        }
        _ = node.syncNativeContacts(contacts: records)
    }

    private func fetchContactGroupsByIdentifier() -> [String: [String]] {
        var result: [String: [String]] = [:]
        guard let groups = try? contactStore.groups(matching: nil) else { return result }
        let idKey: [CNKeyDescriptor] = [CNContactIdentifierKey as CNKeyDescriptor]
        for group in groups {
            let name = group.name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !name.isEmpty else { continue }
            let predicate = CNContact.predicateForContactsInGroup(withIdentifier: group.identifier)
            guard let members = try? contactStore.unifiedContacts(matching: predicate, keysToFetch: idKey) else {
                continue
            }
            for member in members {
                result[member.identifier, default: []].append(name)
            }
        }
        return result
    }

    private func syncCalendarNow(node: SubverseNode?) {
        guard let node, osPermissionStatus(domain: .calendar) == .granted else { return }
        let ekCalendars = eventStore.calendars(for: .event)
        let defaultCalId = eventStore.defaultCalendarForNewEvents?.calendarIdentifier
        let calendars = ekCalendars.map { cal in
            NativeCalendarRecord(
                sourceId: "apple_cal_\(cal.calendarIdentifier)",
                name: cal.title,
                color: cal.cgColor.flatMap(Self.hexColorString),
                isPrimary: cal.calendarIdentifier == defaultCalId,
                description: ""
            )
        }

        let start = Date().addingTimeInterval(-365 * 24 * 3600)
        let end = Date().addingTimeInterval(730 * 24 * 3600)
        let predicate = eventStore.predicateForEvents(withStart: start, end: end, calendars: ekCalendars)
        let ekEvents = eventStore.events(matching: predicate)

        var seenIds = Set<String>()
        var events: [NativeCalendarEventRecord] = []
        for ev in ekEvents {
            let sid = "apple_event_\(ev.eventIdentifier ?? UUID().uuidString)"
            guard seenIds.insert(sid).inserted else { continue }

            let status: String
            switch ev.status {
            case .canceled: status = "CANCELLED"
            case .tentative: status = "TENTATIVE"
            default: status = "CONFIRMED"
            }

            let organizer = ev.organizer.map { org in
                NativeAttendeeField(
                    name: org.name ?? "",
                    email: Self.extractEmail(from: org.url),
                    status: "ACCEPTED",
                    isOrganizer: true
                )
            }
            let attendees = (ev.attendees ?? []).map { att in
                let partStat: String
                switch att.participantStatus {
                case .accepted: partStat = "ACCEPTED"
                case .declined: partStat = "DECLINED"
                case .tentative: partStat = "TENTATIVE"
                default: partStat = "NEEDS-ACTION"
                }
                return NativeAttendeeField(
                    name: att.name ?? "",
                    email: Self.extractEmail(from: att.url),
                    status: partStat,
                    isOrganizer: false
                )
            }
            let reminders: [UInt32] = (ev.alarms ?? []).compactMap { alarm in
                let mins = Int((abs(alarm.relativeOffset) / 60.0).rounded())
                return mins >= 0 ? UInt32(mins) : nil
            }
            let rrule = ev.recurrenceRules?.first.map(Self.formatRrule)

            events.append(
                NativeCalendarEventRecord(
                    sourceId: sid,
                    calendarSourceId: "apple_cal_\(ev.calendar.calendarIdentifier)",
                    calendarName: ev.calendar.title,
                    title: ev.title ?? "Untitled Event",
                    description: ev.notes ?? "",
                    location: ev.location ?? "",
                    url: ev.url?.absoluteString ?? "",
                    status: status,
                    isAllDay: ev.isAllDay,
                    startEpochMs: Int64((ev.startDate.timeIntervalSince1970 * 1000.0).rounded()),
                    endEpochMs: ev.endDate.map { Int64(($0.timeIntervalSince1970 * 1000.0).rounded()) },
                    rrule: rrule,
                    reminderMinutes: reminders,
                    organizer: organizer,
                    attendees: attendees
                )
            )
        }
        _ = node.syncNativeCalendar(calendars: calendars, events: events)
    }

    // MARK: - Formatting Helpers

    private static func makeMutableContact(from contact: NativeContactRecord) -> CNMutableContact {
        let mutable = CNMutableContact()
        mutable.givenName = contact.firstName
        mutable.familyName = contact.lastName
        if mutable.givenName.isEmpty && mutable.familyName.isEmpty {
            let parts = contact.fullName.split(separator: " ", maxSplits: 1)
            if let first = parts.first { mutable.givenName = String(first) }
            if parts.count > 1 { mutable.familyName = String(parts[1]) }
        }
        mutable.organizationName = contact.organization
        mutable.note = contact.notes
        mutable.phoneNumbers = contact.phones.map { p in
            CNLabeledValue(
                label: p.label.isEmpty ? CNLabelPhoneNumberMobile : p.label,
                value: CNPhoneNumber(stringValue: p.number)
            )
        }
        mutable.emailAddresses = contact.emails.map { e in
            CNLabeledValue(
                label: e.label.isEmpty ? CNLabelHome : e.label,
                value: e.address as NSString
            )
        }
        mutable.postalAddresses = contact.addresses.map { a in
            let pa = CNMutablePostalAddress()
            pa.street = a.street
            pa.city = a.city
            pa.state = a.region
            pa.postalCode = a.postalCode
            pa.country = a.country
            return CNLabeledValue(label: a.label.isEmpty ? CNLabelHome : a.label, value: pa)
        }
        return mutable
    }

    #if os(macOS)
    private static func buildSimpleIcs(from event: NativeCalendarEventRecord) -> String {
        let fmt = DateFormatter()
        fmt.locale = Locale(identifier: "en_US_POSIX")
        fmt.timeZone = TimeZone(secondsFromGMT: 0)
        fmt.dateFormat = "yyyyMMdd'T'HHmmss'Z'"
        let start = event.startEpochMs != 0
            ? Date(timeIntervalSince1970: Double(event.startEpochMs) / 1000.0)
            : Date()
        let end = event.endEpochMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
            ?? start.addingTimeInterval(3600)
        let summary = event.title.replacingOccurrences(of: "\n", with: " ")
        let desc = event.description.replacingOccurrences(of: "\n", with: "\\n")
        let loc = event.location.replacingOccurrences(of: "\n", with: " ")
        return """
        BEGIN:VCALENDAR
        VERSION:2.0
        PRODID:-//Subverse//Apple//EN
        BEGIN:VEVENT
        UID:\(UUID().uuidString)
        DTSTAMP:\(fmt.string(from: Date()))
        DTSTART:\(fmt.string(from: start))
        DTEND:\(fmt.string(from: end))
        SUMMARY:\(summary)
        DESCRIPTION:\(desc)
        LOCATION:\(loc)
        END:VEVENT
        END:VCALENDAR
        """
    }
    #endif

    private static func cleanLabel(_ raw: String?) -> String {
        guard let raw, !raw.isEmpty else { return "" }
        return CNLabeledValue<NSString>.localizedString(forLabel: raw).lowercased()
    }

    private static func extractEmail(from url: URL) -> String {
        let s = url.absoluteString
        if s.lowercased().hasPrefix("mailto:") {
            return String(s.dropFirst(7)).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        }
        return s.contains("@") ? s.lowercased() : ""
    }

    private static func hexColorString(_ color: CGColor) -> String? {
        guard let comps = color.components, comps.count >= 3 else { return nil }
        let r = Int((comps[0] * 255).rounded())
        let g = Int((comps[1] * 255).rounded())
        let b = Int((comps[2] * 255).rounded())
        return String(format: "#%02X%02X%02X", r, g, b)
    }

    private static func formatRrule(_ rule: EKRecurrenceRule) -> String {
        let freq: String
        switch rule.frequency {
        case .daily: freq = "DAILY"
        case .weekly: freq = "WEEKLY"
        case .monthly: freq = "MONTHLY"
        case .yearly: freq = "YEARLY"
        @unknown default: freq = "WEEKLY"
        }
        var parts = ["FREQ=\(freq)"]
        if rule.interval > 1 {
            parts.append("INTERVAL=\(rule.interval)")
        }
        if let days = rule.daysOfTheWeek, !days.isEmpty {
            let codes = days.compactMap { d -> String? in
                switch d.dayOfTheWeek {
                case .monday: return "MO"
                case .tuesday: return "TU"
                case .wednesday: return "WE"
                case .thursday: return "TH"
                case .friday: return "FR"
                case .saturday: return "SA"
                case .sunday: return "SU"
                @unknown default: return nil
                }
            }
        if !codes.isEmpty {
            parts.append("BYDAY=\(codes.joined(separator: ","))")
        }
        }
        return parts.joined(separator: ";")
    }
}

extension ApplePimBridge: CLLocationManagerDelegate {
    public func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        let mapped = Self.mapLocationAuthStatus(manager.authorizationStatus)
        guard mapped != .notDetermined else { return }
        let sem = stateQueue.sync { () -> DispatchSemaphore? in
            let s = self.pendingLocationAuthSem
            self.pendingLocationAuthSem = nil
            return s
        }
        sem?.signal()
    }

    public func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard let latest = locations.last else { return }
        let rec = Self.mapCoreLocation(latest)
        stateQueue.async { [weak self] in
            guard let node = self?.activeNode else { return }
            _ = node.syncNativeLocation(location: rec)
        }
    }

    public func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
        _ = error
    }
}

#if os(iOS)
extension ApplePimBridge: CNContactViewControllerDelegate, EKEventEditViewDelegate {
    @MainActor
    @objc fileprivate func dismissPresentedSheet() {
        Self.topViewController()?.dismiss(animated: true)
    }

    nonisolated public func contactViewController(_ viewController: CNContactViewController, didCompleteWith contact: CNContact?) {
        DispatchQueue.main.async {
            viewController.dismiss(animated: true)
        }
    }

    nonisolated public func eventEditViewController(
        _ controller: EKEventEditViewController,
        didCompleteWith action: EKEventEditViewAction
    ) {
        DispatchQueue.main.async {
            controller.dismiss(animated: true)
        }
    }

    @MainActor
    fileprivate static func topViewController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .filter { $0.activationState == .foregroundActive }
        let root = scenes.first?.windows.first(where: { $0.isKeyWindow })?.rootViewController
            ?? scenes.first?.windows.first?.rootViewController
        var current = root
        while let presented = current?.presentedViewController {
            current = presented
        }
        return current
    }
}
#endif
