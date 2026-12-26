import Foundation
@preconcurrency import SubverseCoreFFI

#if os(iOS)
import BackgroundTasks
import UIKit
#endif

/// Coordinates iOS/iPadOS background P2P lifecycle:
/// 1. ~20s `UIApplication.shared.beginBackgroundTask` suspend flush grace period when backgrounded
/// 2. Periodic `BGAppRefreshTask` (`org.skyrod.subverse.refresh`) calling `SubverseNode.syncOnceForBackground(waitMs: 12_000)`
/// (On macOS, `SubverseNode` stays continuously live while the app is open.)
public final class SubverseBackgroundSync: @unchecked Sendable {
    public static let shared = SubverseBackgroundSync()
    public static var refreshTaskIdentifier: String {
        if let permitted = Bundle.main.object(forInfoDictionaryKey: "BGTaskSchedulerPermittedIdentifiers") as? [String],
           let first = permitted.first,
           !first.isEmpty
        {
            return first
        }
        return "org.skyrod.subverse.refresh"
    }

    private let lock = NSLock()
    private var isRegistered = false
    #if os(iOS)
    private var activeSuspendTaskId: UIBackgroundTaskIdentifier = .invalid
    private var suspendFlushTask: Task<Void, Never>?
    #endif

    private init() {}

    /// Registers `org.skyrod.subverse.refresh` with `BGTaskScheduler` during app launch (`SubverseApp.init`).
    public func registerIfNeeded(nodeProvider: @escaping @Sendable () async -> SubverseNode?) {
        #if os(iOS)
        lock.lock()
        let already = isRegistered
        isRegistered = true
        lock.unlock()
        guard !already else { return }

        BGTaskScheduler.shared.register(
            forTaskWithIdentifier: Self.refreshTaskIdentifier,
            using: nil
        ) { task in
            guard let appRefreshTask = task as? BGAppRefreshTask else {
                task.setTaskCompleted(success: false)
                return
            }
            self.handleAppRefresh(task: appRefreshTask, nodeProvider: nodeProvider)
        }
        #else
        _ = nodeProvider
        #endif
    }

    @MainActor
    public func handleSceneTransition(foreground: Bool, node: SubverseNode?) {
        #if os(iOS)
        if foreground {
            endSuspendGraceIfActive()
        } else {
            scheduleNextAppRefresh()
            if let node {
                beginSuspendGrace(node: node)
            }
        }
        #else
        _ = foreground
        _ = node
        #endif
    }

    public func scheduleNextAppRefresh() {
        #if os(iOS)
        let request = BGAppRefreshTaskRequest(identifier: Self.refreshTaskIdentifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        try? BGTaskScheduler.shared.submit(request)
        #endif
    }

    #if os(iOS)
    private final class RefreshTaskCompletionBox: @unchecked Sendable {
        private let lock = NSLock()
        private var task: BGAppRefreshTask?

        init(_ task: BGAppRefreshTask) {
            self.task = task
        }

        func complete(success: Bool) {
            lock.lock()
            let pending = task
            task = nil
            lock.unlock()
            pending?.setTaskCompleted(success: success)
        }
    }

    private func handleAppRefresh(
        task: BGAppRefreshTask,
        nodeProvider: @escaping @Sendable () async -> SubverseNode?
    ) {
        scheduleNextAppRefresh()
        let box = RefreshTaskCompletionBox(task)

        let syncWork = Task.detached(priority: .utility) {
            guard let node = await nodeProvider() else {
                box.complete(success: false)
                return
            }
            _ = node.syncOnceForBackground(waitMs: 12_000)
            box.complete(success: !Task.isCancelled)
        }

        task.expirationHandler = {
            syncWork.cancel()
            box.complete(success: false)
        }
    }

    @MainActor
    private func beginSuspendGrace(node: SubverseNode) {
        endSuspendGraceIfActive()
        let bgId = UIApplication.shared.beginBackgroundTask(withName: "SubverseSuspendFlush") { [weak self] in
            self?.endSuspendGraceIfActive()
        }
        guard bgId != .invalid else { return }

        lock.lock()
        activeSuspendTaskId = bgId
        suspendFlushTask = Task.detached(priority: .utility) { [weak self] in
            _ = node.syncOnceForBackground(waitMs: 6_000)
            self?.endSuspendGraceIfActive()
        }
        lock.unlock()
    }

    private func endSuspendGraceIfActive() {
        lock.lock()
        let taskId = activeSuspendTaskId
        activeSuspendTaskId = .invalid
        let flushTask = suspendFlushTask
        suspendFlushTask = nil
        lock.unlock()

        flushTask?.cancel()
        if taskId != .invalid {
            Task { @MainActor in
                UIApplication.shared.endBackgroundTask(taskId)
            }
        }
    }
    #endif
}
