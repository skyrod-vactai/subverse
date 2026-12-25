import Contacts
import ContactsUI
import EventKit
import EventKitUI
import Foundation
import UIKit

/// iOS/iPadOS bridge for Contacts (`Contacts`/`ContactsUI`) and Calendar (`EventKit`/`EventKitUI`).
/// Reads native stores only after a user enables a Contacts/Calendar weave or reads `node [os ...]`,
/// and presents native in-app add sheets (`CNContactViewController` / `EKEventEditViewController`)
/// with zero `.vcf` / `.ics` file juggling.
final class IosPimBridge: NSObject, CNContactViewControllerDelegate, EKEventEditViewDelegate {
    static let shared = IosPimBridge()

    private let contactStore = CNContactStore()
    private let eventStore = EKEventStore()
    private let stateQueue = DispatchQueue(label: "org.skyrod.subverse.pim", qos: .utility)

    private var contactsObserverToken: NSObjectProtocol?
    private var calendarObserverToken: NSObjectProtocol?
    private var contactsDebounceWork: DispatchWorkItem?
    private var calendarDebounceWork: DispatchWorkItem?

    private weak var activeNode: SubverseNode?

    private override init() {
        super.init()
    }

    func attachNode(_ node: SubverseNode?) {
        stateQueue.sync {
            self.activeNode = node
        }
    }

    // MARK: - Permissions

    func osPermissionStatus(domain: OsDataDomain) -> OsPermissionStatus {
        switch domain {
        case .contacts:
            switch CNContactStore.authorizationStatus(for: .contacts) {
            case .authorized:
                return .granted
            case .notDetermined:
                return .notDetermined
            case .denied, .restricted:
                return .denied
            case .limited:
                return .granted
            @unknown default:
                return .denied
            }
        case .calendar:
            let status = EKEventStore.authorizationStatus(for: .event)
            switch status {
            case .fullAccess, .authorized:
                return .granted
            case .notDetermined:
                return .notDetermined
            case .writeOnly, .denied, .restricted:
                return .denied
            @unknown default:
                return .denied
            }
        }
    }

    func ensureOsDomainStarted(domain: OsDataDomain, node: SubverseNode?) -> Bool {
        if let node {
            attachNode(node)
        }
        var status = osPermissionStatus(domain: domain)
        if status == .notDetermined {
            let granted = requestPermissionBlocking(domain: domain)
            status = granted ? .granted : osPermissionStatus(domain: domain)
        }
        guard status == .granted else {
            return false
        }

        switch domain {
        case .contacts:
            registerContactsObserverIfNeeded()
            syncContactsNow(node: node ?? currentNode())
        case .calendar:
            registerCalendarObserverIfNeeded()
            syncCalendarNow(node: node ?? currentNode())
        }
        return true
    }

    func refreshActiveDomains(node: SubverseNode) {
        attachNode(node)
        stateQueue.async {
            if self.contactsObserverToken != nil && self.osPermissionStatus(domain: .contacts) == .granted {
                self.syncContactsNow(node: node)
            }
            if self.calendarObserverToken != nil && self.osPermissionStatus(domain: .calendar) == .granted {
                self.syncCalendarNow(node: node)
            }
        }
    }

    private func currentNode() -> SubverseNode? {
        stateQueue.sync { activeNode }
    }

    private func requestPermissionBlocking(domain: OsDataDomain) -> Bool {
        let sem = DispatchSemaphore(value: 0)
        var granted = false
        switch domain {
        case .contacts:
            contactStore.requestAccess(for: .contacts) { ok, _ in
                granted = ok
                sem.signal()
            }
        case .calendar:
            if #available(iOS 17.0, *) {
                eventStore.requestFullAccessToEvents { ok, _ in
                    granted = ok
                    sem.signal()
                }
            } else {
                eventStore.requestAccess(to: .event) { ok, _ in
                    granted = ok
                    sem.signal()
                }
            }
        }
        _ = sem.wait(timeout: .now() + 45)
        return granted
    }

    // MARK: - Live Observers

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
        stateQueue.async {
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
        stateQueue.async {
            self.calendarDebounceWork?.cancel()
            let work = DispatchWorkItem { [weak self] in
                guard let self, let node = self.activeNode else { return }
                self.syncCalendarNow(node: node)
            }
            self.calendarDebounceWork = work
            self.stateQueue.asyncAfter(deadline: .now() + .milliseconds(1500), execute: work)
        }
    }

    // MARK: - Native Store Readers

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
            CNContactNoteKey as CNKeyDescriptor,
            CNContactFormatter.descriptorForRequiredKeys(for: .fullName)
        ]

        var records: [NativeContactRecord] = []
        let request = CNContactFetchRequest(keysToFetch: keys)
        try? contactStore.enumerateContacts(with: request) { contact, _ in
            let fullName = CNContactFormatter.string(from: contact, style: .fullName)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
                ?? "\(contact.givenName) \(contact.familyName)".trimmingCharacters(in: .whitespacesAndNewlines)

            let phones = contact.phoneNumbers.map { lv in
                NativePhoneField(
                    label: Self.cleanLabel(lv.label),
                    number: lv.value.stringValue
                )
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
                        sourceId: "ios_contact_\(contact.identifier)",
                        fullName: fullName,
                        firstName: contact.givenName,
                        lastName: contact.familyName,
                        organization: contact.organizationName,
                        notes: contact.note,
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
                sourceId: "ios_cal_\(cal.calendarIdentifier)",
                name: cal.title,
                color: cal.cgColor.map(Self.hexColorString),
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
            let sid = "ios_event_\(ev.eventIdentifier ?? UUID().uuidString)"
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
                    calendarSourceId: "ios_cal_\(ev.calendar.calendarIdentifier)",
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

    // MARK: - 1-Tap In-App Native Add Sheets

    func presentNativeAddContact(_ contact: NativeContactRecord) -> Bool {
        DispatchQueue.main.async {
            guard let presenter = Self.topViewController() else { return }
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
                return CNLabeledValue(
                    label: a.label.isEmpty ? CNLabelHome : a.label,
                    value: pa
                )
            }

            let vc = CNContactViewController(forUnknownContact: mutable)
            vc.contactStore = self.contactStore
            vc.delegate = self
            vc.navigationItem.leftBarButtonItem = UIBarButtonItem(
                barButtonSystemItem: .cancel,
                target: self,
                action: #selector(self.dismissPresentedContact)
            )
            let nav = UINavigationController(rootViewController: vc)
            presenter.present(nav, animated: true)
        }
        return true
    }

    @objc private func dismissPresentedContact() {
        Self.topViewController()?.dismiss(animated: true)
    }

    func contactViewController(_ viewController: CNContactViewController, didCompleteWith contact: CNContact?) {
        viewController.dismiss(animated: true)
    }

    func presentNativeAddCalendarEvent(_ event: NativeCalendarEventRecord) -> Bool {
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
            if event.startEpochMs != 0 {
                ekEvent.startDate = Date(timeIntervalSince1970: Double(event.startEpochMs) / 1000.0)
            } else {
                ekEvent.startDate = Date()
            }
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
    }

    func eventEditViewController(
        _ controller: EKEventEditViewController,
        didCompleteWith action: EKEventEditViewAction
    ) {
        controller.dismiss(animated: true)
    }

    // MARK: - Helpers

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
        guard let components = color.components, components.count >= 3 else { return nil }
        let r = Int((components[0] * 255).rounded())
        let g = Int((components[1] * 255).rounded())
        let b = Int((components[2] * 255).rounded())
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
        if let end = rule.recurrenceEnd {
            if end.occurrenceCount > 0 {
                parts.append("COUNT=\(end.occurrenceCount)")
            } else if let endDate = end.endDate {
                let fmt = ISO8601DateFormatter()
                fmt.formatOptions = [.withYear, .withMonth, .withDay, .withTime, .withTimeZone]
                parts.append("UNTIL=\(fmt.string(from: endDate).replacingOccurrences(of: "-", with: "").replacingOccurrences(of: ":", with: ""))")
            }
        }
        return parts.joined(separator: ";")
    }

    private static func topViewController() -> UIViewController? {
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
