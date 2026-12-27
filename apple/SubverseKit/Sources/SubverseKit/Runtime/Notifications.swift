import Foundation
@preconcurrency import UserNotifications
@preconcurrency import SubverseCoreFFI

/// Local notification delivery and weave deep-link routing (`UNUserNotificationCenter`),
/// grouped by `threadIdentifier = subverse_weave_<weaveId>`.
/// Safely no-ops when running inside headless CLI `swift test` runners where `Bundle.main.bundleIdentifier` is nil.
public final class SubverseNotifications: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    public static let shared = SubverseNotifications()
    public static let openWeaveUserInfoKey = "org.skyrod.subverse.open_weave_id"
    public static let categoryWeaveMessage = "SUBVERSE_WEAVE_MESSAGE"

    private let lock = NSLock()
    private var activeForegroundWeaveId: String?
    private var onOpenWeaveHandler: (@MainActor @Sendable (String) -> Void)?
    private var isConfigured = false

    private override init() {
        super.init()
    }

    private var hasAppBundle: Bool {
        guard let bid = Bundle.main.bundleIdentifier, !bid.isEmpty else {
            return false
        }
        // XCTest runner bundles end in `.xctest` and do not register a user notification proxy
        return !Bundle.main.bundlePath.hasSuffix(".xctest")
    }

    public func configure(onOpenWeave: @escaping @MainActor @Sendable (String) -> Void) {
        lock.lock()
        self.onOpenWeaveHandler = onOpenWeave
        let already = isConfigured
        isConfigured = true
        lock.unlock()

        guard !already, hasAppBundle else { return }
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        let category = UNNotificationCategory(
            identifier: Self.categoryWeaveMessage,
            actions: [],
            intentIdentifiers: [],
            options: []
        )
        center.setNotificationCategories([category])
    }

    public func requestPermissionIfNeeded() {
        guard hasAppBundle else { return }
        UNUserNotificationCenter.current().requestAuthorization(
            options: [.alert, .sound, .badge]
        ) { _, _ in }
    }

    public func setActiveForegroundWeave(_ weaveId: String?) {
        lock.lock()
        activeForegroundWeaveId = weaveId
        lock.unlock()
        if let weaveId {
            clearDelivered(forWeaveId: weaveId)
        }
    }

    public func post(_ payload: NotificationPayload) {
        guard hasAppBundle else { return }

        let content = UNMutableNotificationContent()
        let glyphPrefix = payload.avatarGlyph.trimmingCharacters(in: .whitespacesAndNewlines)
        if let sender = payload.senderName?.trimmingCharacters(in: .whitespacesAndNewlines),
           !sender.isEmpty
        {
            if payload.category == .group {
                content.title = glyphPrefix.isEmpty ? payload.weaveTitle : "\(glyphPrefix) \(payload.weaveTitle)"
                content.subtitle = sender
            } else {
                content.title = payload.title
            }
        } else {
            content.title = glyphPrefix.isEmpty ? payload.title : "\(glyphPrefix) \(payload.title)"
        }
        content.body = payload.body
        content.sound = .default
        content.categoryIdentifier = Self.categoryWeaveMessage
        content.threadIdentifier = "subverse_weave_\(payload.weaveId)"
        content.userInfo = [Self.openWeaveUserInfoKey: payload.weaveId]
        content.interruptionLevel = payload.urgent ? .timeSensitive : .active

        let identifier = "subverse_weave_\(payload.weaveId)_\(payload.timestampMs)"
        let request = UNNotificationRequest(identifier: identifier, content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request, withCompletionHandler: nil)
    }

    public func clearDelivered(forWeaveId weaveId: String) {
        guard hasAppBundle else { return }
        let prefix = "subverse_weave_\(weaveId)"
        UNUserNotificationCenter.current().getDeliveredNotifications { delivered in
            let ids = delivered
                .map(\.request.identifier)
                .filter { $0.hasPrefix(prefix) }
            if !ids.isEmpty {
                UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ids)
            }
        }
    }

    // MARK: - UNUserNotificationCenterDelegate

    public func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let weaveId = notification.request.content.userInfo[Self.openWeaveUserInfoKey] as? String
        lock.lock()
        let fgWeave = activeForegroundWeaveId
        lock.unlock()
        if let weaveId, weaveId == fgWeave {
            completionHandler([])
        } else {
            completionHandler([.banner, .list, .sound])
        }
    }

    public func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if let weaveId = response.notification.request.content.userInfo[Self.openWeaveUserInfoKey] as? String,
           !weaveId.isEmpty
        {
            lock.lock()
            let handler = onOpenWeaveHandler
            lock.unlock()
            if let handler {
                Task { @MainActor in
                    handler(weaveId)
                }
            }
        }
        completionHandler()
    }
}
