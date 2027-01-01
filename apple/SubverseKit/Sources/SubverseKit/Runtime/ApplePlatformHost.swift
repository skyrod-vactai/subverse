import Foundation
import Network
import Security
@preconcurrency import SubverseCoreFFI

extension HostNetworkState: @unchecked Sendable {}
extension HostPowerState: @unchecked Sendable {}
extension NodeEvent: @unchecked Sendable {}

#if os(iOS)
import UIKit
#elseif os(macOS)
import AppKit
import IOKit.ps
#endif

/// Storage backend for `PlatformHost.secure_get` / `secure_set`.
public protocol SecretStore: Sendable {
    func get(key: String) -> Data?
    func set(key: String, value: Data) -> Bool
}

/// Strictly device-local Apple Keychain store (`ThisDeviceOnly`, never iCloud Keychain)
/// so Subverse's per-device working keys remain isolated across paired devices.
public final class DeviceLocalKeychainStore: SecretStore, @unchecked Sendable {
    private let service: String
    private let lock = NSLock()

    public init(service: String = "org.skyrod.subverse.secrets") {
        self.service = service
    }

    public func get(key: String) -> Data? {
        lock.lock()
        defer { lock.unlock() }

        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key,
            kSecAttrSynchronizable as String: false,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        guard status == errSecSuccess, let data = result as? Data else {
            return nil
        }
        return data
    }

    public func set(key: String, value: Data) -> Bool {
        lock.lock()
        defer { lock.unlock() }

        let baseQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key,
            kSecAttrSynchronizable as String: false,
        ]
        let updateAttrs: [String: Any] = [
            kSecValueData as String: value,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let updateStatus = SecItemUpdate(baseQuery as CFDictionary, updateAttrs as CFDictionary)
        if updateStatus == errSecSuccess {
            return true
        }
        var addQuery = baseQuery
        addQuery[kSecValueData as String] = value
        addQuery[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let addStatus = SecItemAdd(addQuery as CFDictionary, nil)
        return addStatus == errSecSuccess
    }
}

/// In-memory secret store for headless unit tests where Keychain access groups are unavailable.
public final class InMemorySecretStore: SecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: Data] = [:]

    public init() {}

    public func get(key: String) -> Data? {
        lock.lock()
        defer { lock.unlock() }
        return storage[key]
    }

    public func set(key: String, value: Data) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        storage[key] = value
        return true
    }
}

/// Bidirectional Apple implementation of `subverse_core::PlatformHost`.
public final class ApplePlatformHost: PlatformHost, @unchecked Sendable {
    private let secretStore: any SecretStore
    private let lock = NSLock()
    private let monitorQueue = DispatchQueue(label: "org.skyrod.subverse.network-monitor")
    private var pathMonitor: NWPathMonitor?
    private var debounceWorkItem: DispatchWorkItem?
    private var currentNetwork: HostNetworkState
    private var currentIosBattery: (level: Int64?, source: String, charging: Bool) = (nil, "unknown", false)
    private var lastNetworkSignature: String?
    private var powerObservers: [NSObjectProtocol] = []

    private weak var attachedNode: SubverseNode?

    private let eventContinuation: AsyncStream<NodeEvent>.Continuation
    public let events: AsyncStream<NodeEvent>

    public init(secretStore: any SecretStore = DeviceLocalKeychainStore()) {
        self.secretStore = secretStore
        self.currentNetwork = HostNetworkState(
            online: true,
            metered: false,
            saver: false,
            kind: "wifi"
        )
        var continuation: AsyncStream<NodeEvent>.Continuation!
        self.events = AsyncStream<NodeEvent>(bufferingPolicy: .bufferingNewest(64)) { cont in
            continuation = cont
        }
        self.eventContinuation = continuation
    }

    deinit {
        stopMonitoring()
        eventContinuation.finish()
    }

    public func attach(node: SubverseNode) {
        lock.lock()
        attachedNode = node
        lock.unlock()
        ApplePimBridge.shared.attach(node: node)
    }

    public func startMonitoring() {
        lock.lock()
        if pathMonitor != nil {
            lock.unlock()
            return
        }
        let monitor = NWPathMonitor()
        pathMonitor = monitor
        lock.unlock()

        monitor.pathUpdateHandler = { [weak self] path in
            self?.handlePathUpdate(path)
        }
        monitor.start(queue: monitorQueue)

        #if os(iOS)
        Task { @MainActor [weak self] in
            UIDevice.current.isBatteryMonitoringEnabled = true
            self?.refreshIosBatterySnapshotOnMain()
        }
        let center = NotificationCenter.default
        let names: [Notification.Name] = [
            UIDevice.batteryStateDidChangeNotification,
            UIDevice.batteryLevelDidChangeNotification,
            Notification.Name.NSProcessInfoPowerStateDidChange,
        ]
        let tokens = names.map { name in
            center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor [weak self] in
                    self?.refreshIosBatterySnapshotOnMain()
                    self?.pushPowerUpdate()
                }
            }
        }
        lock.lock()
        powerObservers = tokens
        lock.unlock()
        #elseif os(macOS)
        let token = NotificationCenter.default.addObserver(
            forName: Notification.Name.NSProcessInfoPowerStateDidChange,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            self?.pushPowerUpdate()
        }
        lock.lock()
        powerObservers = [token]
        lock.unlock()
        #endif
    }

    public func stopMonitoring() {
        lock.lock()
        let monitor = pathMonitor
        pathMonitor = nil
        let work = debounceWorkItem
        debounceWorkItem = nil
        let tokens = powerObservers
        powerObservers = []
        lock.unlock()

        work?.cancel()
        monitor?.cancel()
        for token in tokens {
            NotificationCenter.default.removeObserver(token)
        }
    }

    private func handlePathUpdate(_ path: NWPath) {
        let online = path.status == .satisfied
        let kind: String?
        if !online {
            kind = nil
        } else if path.usesInterfaceType(.wifi) {
            kind = "wifi"
        } else if path.usesInterfaceType(.cellular) {
            kind = "cellular"
        } else if path.usesInterfaceType(.wiredEthernet) {
            kind = "wired"
        } else {
            kind = "other"
        }
        let next = HostNetworkState(
            online: online,
            metered: path.isExpensive,
            saver: path.isConstrained,
            kind: kind
        )
        let ifaceSig = path.availableInterfaces.map(\.name).sorted().joined(separator: ",")
        let ipSig = online ? Self.currentInterfaceIpSignature() : ""
        let sig = "\(next.online)|\(next.metered)|\(next.saver)|\(next.kind ?? "none")|\(ifaceSig)|\(ipSig)"

        lock.lock()
        currentNetwork = next
        if sig == lastNetworkSignature {
            lock.unlock()
            return
        }
        lastNetworkSignature = sig
        debounceWorkItem?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.lock.lock()
            let node = self.attachedNode
            let snapshot = self.currentNetwork
            self.lock.unlock()
            node?.notifyNetworkChanged(state: snapshot)
        }
        debounceWorkItem = work
        lock.unlock()

        let delayMs = online ? 150 : 400
        monitorQueue.asyncAfter(deadline: .now() + .milliseconds(delayMs), execute: work)
    }

    private static func currentInterfaceIpSignature() -> String {
        var ifaddrPtr: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&ifaddrPtr) == 0, let first = ifaddrPtr else { return "" }
        defer { freeifaddrs(first) }
        var ips: [String] = []
        var cur: UnsafeMutablePointer<ifaddrs>? = first
        while let entry = cur {
            let flags = Int32(entry.pointee.ifa_flags)
            let isUp = (flags & IFF_UP) != 0 && (flags & IFF_LOOPBACK) == 0
            if isUp, let addr = entry.pointee.ifa_addr {
                let fam = Int32(addr.pointee.sa_family)
                if fam == AF_INET || fam == AF_INET6 {
                    var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
                    let len = fam == AF_INET
                        ? socklen_t(MemoryLayout<sockaddr_in>.size)
                        : socklen_t(MemoryLayout<sockaddr_in6>.size)
                    if getnameinfo(addr, len, &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 {
                        let ipStr = String(cString: host)
                        if !ipStr.hasPrefix("fe80:") && !ipStr.hasPrefix("169.254.") {
                            ips.append(ipStr)
                        }
                    }
                }
            }
            cur = entry.pointee.ifa_next
        }
        return ips.sorted().joined(separator: ",")
    }

    private func pushPowerUpdate() {
        let next = powerState()
        lock.lock()
        let node = attachedNode
        lock.unlock()
        DispatchQueue.global(qos: .utility).async {
            node?.notifyPowerChanged(state: next)
        }
    }

    // MARK: - PlatformHost

    public func networkState() -> HostNetworkState {
        lock.lock()
        defer { lock.unlock() }
        return currentNetwork
    }

    #if os(iOS)
    @MainActor
    private func refreshIosBatterySnapshotOnMain() {
        let levelRaw = UIDevice.current.batteryLevel
        let level: Int64? = levelRaw >= 0 ? Int64((levelRaw * 100.0).rounded()) : nil
        let state = UIDevice.current.batteryState
        let charging = state == .charging || state == .full
        let source: String
        switch state {
        case .charging, .full:
            source = "ac"
        case .unplugged:
            source = "battery"
        default:
            source = "unknown"
        }
        lock.lock()
        currentIosBattery = (level, source, charging)
        lock.unlock()
    }
    #endif

    public func powerState() -> HostPowerState {
        let lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        #if os(iOS)
        lock.lock()
        let snap = currentIosBattery
        lock.unlock()
        return HostPowerState(source: snap.source, level: snap.level, charging: snap.charging, saver: lowPower)
        #elseif os(macOS)
        if let blob = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
           let list = IOPSCopyPowerSourcesList(blob)?.takeRetainedValue() as? [CFTypeRef],
           let first = list.first,
           let desc = IOPSGetPowerSourceDescription(blob, first)?.takeUnretainedValue() as? [String: Any] {
            let powerSourceState = desc[kIOPSPowerSourceStateKey as String] as? String
            let onAc = powerSourceState == kIOPSACPowerValue
            let isCharging = (desc[kIOPSIsChargingKey as String] as? Bool) ?? onAc
            let curCap = desc[kIOPSCurrentCapacityKey as String] as? Int
            let maxCap = desc[kIOPSMaxCapacityKey as String] as? Int
            let level: Int64?
            if let curCap, let maxCap, maxCap > 0 {
                level = Int64((Double(curCap) / Double(maxCap) * 100.0).rounded())
            } else {
                level = nil
            }
            return HostPowerState(
                source: onAc ? "ac" : "battery",
                level: level,
                charging: isCharging || onAc,
                saver: lowPower
            )
        }
        return HostPowerState(source: "ac", level: nil, charging: true, saver: lowPower)
        #else
        return HostPowerState(source: "unknown", level: nil, charging: false, saver: lowPower)
        #endif
    }

    public func osEntropy(numBytes: UInt32) -> Data {
        var bytes = Data(count: Int(numBytes))
        let status = bytes.withUnsafeMutableBytes { rawBuf -> OSStatus in
            guard let base = rawBuf.baseAddress else { return errSecParam }
            return SecRandomCopyBytes(kSecRandomDefault, Int(numBytes), base)
        }
        return status == errSecSuccess ? bytes : Data()
    }

    public func secureGet(key: String) -> Data? {
        secretStore.get(key: key)
    }

    public func secureSet(key: String, value: Data) -> Bool {
        secretStore.set(key: key, value: value)
    }

    public func setMulticastLock(enabled: Bool) {
        // Apple platforms control multicast via Info.plist + Multicast entitlement rather than a runtime Wi-Fi lock.
        _ = enabled
    }

    public func launchPaymentUri(uri: String) -> Bool {
        guard let url = URL(string: uri) else { return false }
        #if os(iOS)
        DispatchQueue.main.async {
            UIApplication.shared.open(url, options: [:], completionHandler: nil)
        }
        return true
        #elseif os(macOS)
        return NSWorkspace.shared.open(url)
        #else
        return false
        #endif
    }

    public func osPermissionStatus(domain: OsDataDomain) -> OsPermissionStatus {
        ApplePimBridge.shared.osPermissionStatus(domain: domain)
    }

    public func ensureOsDomainStarted(domain: OsDataDomain) -> Bool {
        lock.lock()
        let node = attachedNode
        lock.unlock()
        return ApplePimBridge.shared.ensureOsDomainStarted(domain: domain, node: node)
    }

    public func stopOsDomain(domain: OsDataDomain) {
        ApplePimBridge.shared.stopOsDomain(domain: domain)
    }

    public func presentNativeAddContact(contact: NativeContactRecord) -> Bool {
        ApplePimBridge.shared.presentNativeAddContact(contact)
    }

    public func presentNativeAddCalendarEvent(event: NativeCalendarEventRecord) -> Bool {
        ApplePimBridge.shared.presentNativeAddCalendarEvent(event)
    }

    public func onEvent(event: NodeEvent) {
        eventContinuation.yield(event)
    }
}
