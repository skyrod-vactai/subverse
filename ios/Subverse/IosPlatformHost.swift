import Combine
import Foundation
import Network
import Security
import UIKit

/// iOS/iPadOS implementation of `PlatformHost`, mirroring `AndroidPlatformHost.kt`.
final class IosPlatformHost: PlatformHost {
    private static let keychainService = "org.skyrod.subverse.keystore"

    private let monitorQueue = DispatchQueue(label: "org.skyrod.subverse.netmonitor", qos: .utility)
    private let stateLock = NSLock()
    private let pathMonitor = NWPathMonitor()

    private var currentNetwork = HostNetworkState(
        online: true,
        metered: false,
        saver: false,
        kind: "wifi"
    )
    private var lastPowerSignature: PowerSignature?
    private var netDebounceWorkItem: DispatchWorkItem?
    private var monitoringStarted = false

    weak var attachedNode: SubverseNode?

    let eventsSubject = PassthroughSubject<NodeEvent, Never>()
    @Published private(set) var liveNetwork = HostNetworkState(
        online: true,
        metered: false,
        saver: false,
        kind: "wifi"
    )

    private struct PowerSignature: Equatable {
        let source: String
        let charging: Bool
        let saver: Bool
    }

    func startMonitoring() {
        stateLock.lock()
        if monitoringStarted {
            stateLock.unlock()
            return
        }
        monitoringStarted = true
        stateLock.unlock()

        DispatchQueue.main.async {
            UIDevice.current.isBatteryMonitoringEnabled = true
        }

        let initialPow = powerState()
        stateLock.lock()
        lastPowerSignature = PowerSignature(
            source: initialPow.source,
            charging: initialPow.charging,
            saver: initialPow.saver
        )
        stateLock.unlock()

        pathMonitor.pathUpdateHandler = { [weak self] path in
            self?.handlePathUpdate(path)
        }
        pathMonitor.start(queue: monitorQueue)

        let nc = NotificationCenter.default
        nc.addObserver(
            self,
            selector: #selector(handlePowerNotification),
            name: UIDevice.batteryStateDidChangeNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(handlePowerNotification),
            name: UIDevice.batteryLevelDidChangeNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(handlePowerNotification),
            name: NSNotification.Name.NSProcessInfoPowerStateDidChange,
            object: nil
        )
    }

    @objc private func handlePowerNotification() {
        let nextPower = powerState()
        let nextSig = PowerSignature(
            source: nextPower.source,
            charging: nextPower.charging,
            saver: nextPower.saver
        )

        stateLock.lock()
        let changed = (nextSig != lastPowerSignature)
        if changed {
            lastPowerSignature = nextSig
        }
        let node = attachedNode
        stateLock.unlock()

        if changed {
            DispatchQueue.global(qos: .utility).async {
                node?.notifyPowerChanged(state: nextPower)
            }
        }
    }

    private func handlePathUpdate(_ path: NWPath) {
        let online = (path.status == .satisfied)
        let metered = path.isExpensive
        let saver = path.isConstrained
        let kind: String? = {
            guard online else { return nil }
            if path.usesInterfaceType(.wifi) { return "wifi" }
            if path.usesInterfaceType(.cellular) { return "cellular" }
            if path.usesInterfaceType(.wiredEthernet) { return "wired" }
            return "other"
        }()

        let nextState = HostNetworkState(
            online: online,
            metered: metered,
            saver: saver,
            kind: kind
        )

        stateLock.lock()
        if nextState == currentNetwork {
            stateLock.unlock()
            return
        }
        currentNetwork = nextState
        netDebounceWorkItem?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.stateLock.lock()
            let node = self.attachedNode
            self.stateLock.unlock()
            node?.notifyNetworkChanged(state: nextState)
        }
        netDebounceWorkItem = work
        stateLock.unlock()

        DispatchQueue.main.async { [weak self] in
            self?.liveNetwork = nextState
        }
        monitorQueue.asyncAfter(deadline: .now() + .milliseconds(500), execute: work)
    }

    // MARK: - PlatformHost

    func networkState() -> HostNetworkState {
        stateLock.lock()
        defer { stateLock.unlock() }
        return currentNetwork
    }

    func powerState() -> HostPowerState {
        let saver = ProcessInfo.processInfo.isLowPowerModeEnabled
        let readDeviceBattery: () -> (UIDevice.BatteryState, Float) = {
            if !UIDevice.current.isBatteryMonitoringEnabled {
                UIDevice.current.isBatteryMonitoringEnabled = true
            }
            return (UIDevice.current.batteryState, UIDevice.current.batteryLevel)
        }

        let (batteryState, rawLevel): (UIDevice.BatteryState, Float)
        if Thread.isMainThread {
            (batteryState, rawLevel) = readDeviceBattery()
        } else {
            (batteryState, rawLevel) = DispatchQueue.main.sync(execute: readDeviceBattery)
        }

        let level: Int64? = rawLevel >= 0.0 ? Int64((rawLevel * 100.0).rounded()) : nil
        let charging = (batteryState == .charging || batteryState == .full)
        let source: String = {
            if charging { return "ac" }
            if batteryState == .unplugged { return "battery" }
            return level == nil ? "ac" : "unknown"
        }()

        return HostPowerState(
            source: source,
            level: level,
            charging: charging,
            saver: saver
        )
    }

    func osEntropy(numBytes: UInt32) -> Data {
        let count = Int(numBytes)
        guard count > 0 else { return Data() }
        var bytes = Data(count: count)
        let status = bytes.withUnsafeMutableBytes { rawBuf -> OSStatus in
            guard let base = rawBuf.baseAddress else { return errSecParam }
            return SecRandomCopyBytes(kSecRandomDefault, count, base)
        }
        if status == errSecSuccess {
            return bytes
        }
        // Fallback to SystemRandomNumberGenerator if SecRandomCopyBytes ever fails
        var rng = SystemRandomNumberGenerator()
        return Data((0..<count).map { _ in UInt8.random(in: 0...255, using: &rng) })
    }

    func secureGet(key: String) -> Data? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.keychainService,
            kSecAttrAccount as String: key,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        guard status == errSecSuccess, let data = item as? Data else {
            return nil
        }
        return data
    }

    func secureSet(key: String, value: Data) -> Bool {
        let baseQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.keychainService,
            kSecAttrAccount as String: key
        ]
        let attributesToUpdate: [String: Any] = [
            kSecValueData as String: value,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]

        let updateStatus = SecItemUpdate(baseQuery as CFDictionary, attributesToUpdate as CFDictionary)
        if updateStatus == errSecSuccess {
            return true
        }
        if updateStatus == errSecItemNotFound {
            var addQuery = baseQuery
            for (k, v) in attributesToUpdate {
                addQuery[k] = v
            }
            let addStatus = SecItemAdd(addQuery as CFDictionary, nil)
            return addStatus == errSecSuccess
        }
        return false
    }

    func setMulticastLock(enabled: Bool) {
        // iOS does not expose an explicit Wi-Fi MulticastLock API; LAN discovery uses
        // NSLocalNetworkUsageDescription + NSBonjourServices in Info.plist.
        _ = enabled
    }

    func launchPaymentUri(uri: String) -> Bool {
        guard let url = URL(string: uri) else { return false }
        DispatchQueue.main.async {
            UIApplication.shared.open(url, options: [:], completionHandler: nil)
        }
        return true
    }

    func osPermissionStatus(domain: OsDataDomain) -> OsPermissionStatus {
        IosPimBridge.shared.osPermissionStatus(domain: domain)
    }

    func ensureOsDomainStarted(domain: OsDataDomain) -> Bool {
        IosPimBridge.shared.ensureOsDomainStarted(domain: domain, node: attachedNode)
    }

    func presentNativeAddContact(contact: NativeContactRecord) -> Bool {
        IosPimBridge.shared.presentNativeAddContact(contact)
    }

    func presentNativeAddCalendarEvent(event: NativeCalendarEventRecord) -> Bool {
        IosPimBridge.shared.presentNativeAddCalendarEvent(event)
    }

    func onEvent(event: NodeEvent) {
        if case let .notify(notification) = event {
            SubverseNotifications.shared.postWeaveNotification(notification)
        }
        eventsSubject.send(event)
    }
}
