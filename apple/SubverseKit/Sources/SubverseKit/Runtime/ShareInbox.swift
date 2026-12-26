import Foundation
@preconcurrency import SubverseCoreFFI

/// Shared App Group JSON manifest written by the zero-Rust iOS Share Extension
/// (`apple/ShareExtension/ShareViewController.swift`) and drained by `SubverseRuntime`
/// whenever the main app boots, enters the foreground, or receives `subverse://ingest-inbox`.
public struct ShareInboxEnvelope: Codable, Equatable, Sendable {
    public var kind: String
    public var filename: String?
    public var mimeType: String?
    public var text: String?
    public var relativePayloadPath: String?
    public var createdAtMs: Int64

    public init(
        kind: String,
        filename: String? = nil,
        mimeType: String? = nil,
        text: String? = nil,
        relativePayloadPath: String? = nil,
        createdAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000.0)
    ) {
        self.kind = kind
        self.filename = filename
        self.mimeType = mimeType
        self.text = text
        self.relativePayloadPath = relativePayloadPath
        self.createdAtMs = createdAtMs
    }
}

public enum ShareInboxDrainer {
    public static var appGroupIdentifier: String {
        if let configured = Bundle.main.object(forInfoDictionaryKey: "SubverseAppGroupIdentifier") as? String,
           !configured.isEmpty
        {
            return configured
        }
        return "group.org.skyrod.subverse"
    }
    public static let deepLinkScheme = "subverse"
    public static let ingestInboxHost = "ingest-inbox"

    public static func defaultInboxDirectory() -> URL? {
        if let groupRoot = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: appGroupIdentifier
        ) {
            return groupRoot.appendingPathComponent("ShareInbox", isDirectory: true)
        }
        let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
        return appSupport?
            .appendingPathComponent("Subverse", isDirectory: true)
            .appendingPathComponent("ShareInbox", isDirectory: true)
    }

    /// Writes a staged envelope + optional binary payload into `inboxDirectory` atomically.
    /// Useful for macOS Share/Services handoff and deterministic unit tests.
    @discardableResult
    public static func stage(
        envelope: ShareInboxEnvelope,
        payloadData: Data? = nil,
        in inboxDirectory: URL
    ) throws -> URL {
        let fm = FileManager.default
        try fm.createDirectory(at: inboxDirectory, withIntermediateDirectories: true)

        var finalEnvelope = envelope
        let uuid = UUID().uuidString
        if let payloadData {
            let ext = ((envelope.filename ?? "") as NSString).pathExtension
            let suffix = ext.isEmpty ? "bin" : ext
            let payloadName = "payload_\(uuid).\(suffix)"
            let payloadURL = inboxDirectory.appendingPathComponent(payloadName)
            try payloadData.write(to: payloadURL, options: .atomic)
            finalEnvelope.relativePayloadPath = payloadName
        }

        let manifestName = String(format: "manifest_%013lld_%@.json", finalEnvelope.createdAtMs, uuid)
        let manifestURL = inboxDirectory.appendingPathComponent(manifestName)
        let encoded = try JSONEncoder().encode(finalEnvelope)
        try encoded.write(to: manifestURL, options: .atomic)
        return manifestURL
    }

    /// Drains all `manifest_*.json` envelopes in chronological filename order onto `node`'s Global Stack.
    /// Each manifest + payload is deleted once ingested (or cleaned up if corrupt).
    public static func drain(
        inboxDirectory: URL,
        node: SubverseNode
    ) -> (ingestedCount: Int, firstError: String?) {
        let fm = FileManager.default
        guard let entries = try? fm.contentsOfDirectory(
            at: inboxDirectory,
            includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles]
        ) else {
            return (0, nil)
        }

        let manifests = entries
            .filter { $0.lastPathComponent.hasPrefix("manifest_") && $0.pathExtension == "json" }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }

        guard !manifests.isEmpty else { return (0, nil) }

        var count = 0
        var firstError: String?

        for manifestURL in manifests {
            guard let raw = try? Data(contentsOf: manifestURL),
                  let env = try? JSONDecoder().decode(ShareInboxEnvelope.self, from: raw)
            else {
                try? fm.removeItem(at: manifestURL)
                continue
            }

            let payloadURL = env.relativePayloadPath.map { inboxDirectory.appendingPathComponent($0) }
            let outcome: EvalOutcome

            switch env.kind {
            case "text":
                let txt = (env.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                if txt.isEmpty {
                    outcome = EvalOutcome(ok: true, error_message_nil_safe: nil, stackDepth: 0)
                } else {
                    outcome = node.ingestSharedText(text: txt)
                }

            case "vcard":
                if let vcf = env.text, !vcf.isEmpty {
                    outcome = node.ingestSharedVcard(vcfText: vcf)
                } else if let pURL = payloadURL, let vcf = try? String(contentsOf: pURL, encoding: .utf8) {
                    outcome = node.ingestSharedVcard(vcfText: vcf)
                } else {
                    outcome = EvalOutcome(ok: false, errorMessage: "Empty shared vCard", stackDepth: 0)
                }

            case "ical":
                if let ics = env.text, !ics.isEmpty {
                    outcome = node.ingestSharedIcal(icsText: ics)
                } else if let pURL = payloadURL, let ics = try? String(contentsOf: pURL, encoding: .utf8) {
                    outcome = node.ingestSharedIcal(icsText: ics)
                } else {
                    outcome = EvalOutcome(ok: false, errorMessage: "Empty shared calendar event", stackDepth: 0)
                }

            case "image", "file":
                if let pURL = payloadURL, let bytes = try? Data(contentsOf: pURL) {
                    let fname = env.filename ?? pURL.lastPathComponent
                    outcome = MediaIngest.ingestSmart(
                        node: node,
                        filename: fname,
                        mimeHint: env.mimeType,
                        data: bytes
                    ).outcome
                } else {
                    outcome = EvalOutcome(ok: false, errorMessage: "Missing shared file payload", stackDepth: 0)
                }

            default:
                if let pURL = payloadURL, let bytes = try? Data(contentsOf: pURL) {
                    outcome = MediaIngest.ingestSmart(
                        node: node,
                        filename: env.filename ?? "shared.bin",
                        mimeHint: env.mimeType,
                        data: bytes
                    ).outcome
                } else if let txt = env.text, !txt.isEmpty {
                    outcome = node.ingestSharedText(text: txt)
                } else {
                    outcome = EvalOutcome(ok: false, errorMessage: "Unrecognized share item", stackDepth: 0)
                }
            }

            if outcome.ok {
                count += 1
            } else if firstError == nil {
                firstError = outcome.errorMessage ?? "Failed importing shared item"
            }

            if let pURL = payloadURL {
                try? fm.removeItem(at: pURL)
            }
            try? fm.removeItem(at: manifestURL)
        }

        return (count, firstError)
    }
}

private extension EvalOutcome {
    init(ok: Bool, error_message_nil_safe: String?, stackDepth: UInt32) {
        self.init(ok: ok, errorMessage: error_message_nil_safe, stackDepth: stackDepth)
    }
}
