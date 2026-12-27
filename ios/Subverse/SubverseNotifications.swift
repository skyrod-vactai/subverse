import Foundation
import UserNotifications

/// Local notification delivery and weave deep-link routing (`UNUserNotificationCenter`),
/// mirroring `SubverseNotifications.kt`.
final class SubverseNotifications: NSObject, UNUserNotificationCenterDelegate {
    static let shared = SubverseNotifications()
    static let openWeaveUserInfoKey = "org.skyrod.subverse.open_weave_id"
    static let categoryWeaveMessage = "SUBVERSE_WEAVE_MESSAGE"

    var onOpenWeaveRequested: ((String) -> Void)?
    var activeForegroundWeaveId: String?

    private override init() {
        super.init()
    }

    func configure() {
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

    func requestPermissionIfNeeded() {
        UNUserNotificationCenter.current().requestAuthorization(
            options: [.alert, .sound, .badge]
        ) { _, _ in }
    }

    func postWeaveNotification(_ payload: NotificationPayload) {
        let content = UNMutableNotificationContent()
        if let sender = payload.senderName?.trimmingCharacters(in: .whitespacesAndNewlines),
           !sender.isEmpty {
            if payload.category == .group {
                content.title = "\(payload.avatarGlyph) \(payload.weaveTitle)".trimmingCharacters(in: .whitespaces)
                content.subtitle = sender
            } else {
                content.title = payload.title
            }
        } else {
            content.title = "\(payload.avatarGlyph) \(payload.title)".trimmingCharacters(in: .whitespaces)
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

    func cancelForWeave(_ weaveId: String) {
        let prefix = "subverse_weave_\(weaveId)"
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { delivered in
            let ids = delivered
                .map(\.request.identifier)
                .filter { $0.hasPrefix(prefix) }
            if !ids.isEmpty {
                center.removeDeliveredNotifications(withIdentifiers: ids)
            }
        }
    }

    // MARK: - UNUserNotificationCenterDelegate

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let weaveId = notification.request.content.userInfo[Self.openWeaveUserInfoKey] as? String
        if let weaveId, weaveId == activeForegroundWeaveId {
            completionHandler([])
        } else {
            completionHandler([.banner, .list, .sound])
        }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if let weaveId = response.notification.request.content.userInfo[Self.openWeaveUserInfoKey] as? String,
           !weaveId.isEmpty {
            DispatchQueue.main.async { [weak self] in
                self?.onOpenWeaveRequested?(weaveId)
            }
        }
        completionHandler()
    }
}
