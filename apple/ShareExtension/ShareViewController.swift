#if os(iOS)
import Foundation
import UIKit
import UniformTypeIdentifiers

/// Zero-Rust iOS/iPadOS Share Extension ("Send to Subverse").
/// Never boots `SubverseNode` inside the ~120 MB extension cap; instead stages attachments
/// into `<AppGroupContainer>/ShareInbox/` using `ShareInboxEnvelope` JSON manifests so
/// `SubverseRuntime` ingests them onto the Global Stack on next foreground or deep-link open.
final class ShareViewController: UIViewController {
    private static var appGroupIdentifier: String {
        if let configured = Bundle.main.object(forInfoDictionaryKey: "SubverseAppGroupIdentifier") as? String,
           !configured.isEmpty
        {
            return configured
        }
        return "group.org.skyrod.subverse"
    }

    private struct ShareInboxEnvelope: Codable {
        var kind: String
        var filename: String?
        var mimeType: String?
        var text: String?
        var relativePayloadPath: String?
        var createdAtMs: Int64
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        Task {
            await stageAllAttachments()
            extensionContext?.completeRequest(returningItems: nil, completionHandler: nil)
        }
    }

    private func stageAllAttachments() async {
        guard let groupRoot = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: Self.appGroupIdentifier
        ) else {
            return
        }
        let inboxDir = groupRoot.appendingPathComponent("ShareInbox", isDirectory: true)
        try? FileManager.default.createDirectory(at: inboxDir, withIntermediateDirectories: true)

        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        let providers = items.flatMap { $0.attachments ?? [] }

        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.vCard.identifier) {
                await stageTextLike(provider, typeId: UTType.vCard.identifier, kind: "vcard", filename: "contact.vcf", mime: "text/x-vcard", inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier("public.calendar-event")
                || provider.hasItemConformingToTypeIdentifier("com.apple.ical.ics")
            {
                let tid = provider.hasItemConformingToTypeIdentifier("public.calendar-event")
                    ? "public.calendar-event"
                    : "com.apple.ical.ics"
                await stageTextLike(provider, typeId: tid, kind: "ical", filename: "event.ics", mime: "text/calendar", inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
                await stageImage(provider, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                await stageFile(provider, typeId: UTType.fileURL.identifier, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
                await stageURL(provider, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) {
                await stageTextLike(provider, typeId: UTType.plainText.identifier, kind: "text", filename: nil, mime: "text/plain", inboxDir: inboxDir)
            } else if let firstType = provider.registeredTypeIdentifiers.first {
                await stageFile(provider, typeId: firstType, inboxDir: inboxDir)
            }
        }
    }

    private func stageTextLike(
        _ provider: NSItemProvider,
        typeId: String,
        kind: String,
        filename: String?,
        mime: String,
        inboxDir: URL
    ) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: typeId) else { return }
        let text: String?
        if let s = item as? String {
            text = s
        } else if let data = item as? Data {
            text = String(data: data, encoding: .utf8)
        } else if let url = item as? URL {
            text = try? String(contentsOf: url, encoding: .utf8)
        } else {
            text = nil
        }
        guard let text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        writeManifest(
            ShareInboxEnvelope(
                kind: kind,
                filename: filename,
                mimeType: mime,
                text: text,
                relativePayloadPath: nil,
                createdAtMs: nowMs()
            ),
            inboxDir: inboxDir
        )
    }

    private func stageURL(_ provider: NSItemProvider, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: UTType.url.identifier) else { return }
        if let url = item as? URL {
            if url.isFileURL {
                copyAndStageFile(url: url, kind: "file", mimeType: mimeForURL(url), inboxDir: inboxDir)
            } else {
                writeManifest(
                    ShareInboxEnvelope(
                        kind: "text",
                        filename: nil,
                        mimeType: "text/plain",
                        text: url.absoluteString,
                        relativePayloadPath: nil,
                        createdAtMs: nowMs()
                    ),
                    inboxDir: inboxDir
                )
            }
        }
    }

    private func stageImage(_ provider: NSItemProvider, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: UTType.image.identifier) else { return }
        if let url = item as? URL {
            copyAndStageFile(url: url, kind: "image", mimeType: mimeForURL(url), inboxDir: inboxDir)
        } else if let img = item as? UIImage, let jpeg = img.jpegData(compressionQuality: 0.90) {
            let uuid = UUID().uuidString
            let payloadName = "payload_\(uuid).jpg"
            let payloadURL = inboxDir.appendingPathComponent(payloadName)
            guard (try? jpeg.write(to: payloadURL, options: .atomic)) != nil else { return }
            writeManifest(
                ShareInboxEnvelope(
                    kind: "image",
                    filename: "shared_\(uuid.prefix(8)).jpg",
                    mimeType: "image/jpeg",
                    text: nil,
                    relativePayloadPath: payloadName,
                    createdAtMs: nowMs()
                ),
                inboxDir: inboxDir
            )
        } else if let data = item as? Data {
            let uuid = UUID().uuidString
            let payloadName = "payload_\(uuid).img"
            let payloadURL = inboxDir.appendingPathComponent(payloadName)
            guard (try? data.write(to: payloadURL, options: .atomic)) != nil else { return }
            writeManifest(
                ShareInboxEnvelope(
                    kind: "image",
                    filename: "shared_\(uuid.prefix(8)).jpg",
                    mimeType: "image/jpeg",
                    text: nil,
                    relativePayloadPath: payloadName,
                    createdAtMs: nowMs()
                ),
                inboxDir: inboxDir
            )
        }
    }

    private func stageFile(_ provider: NSItemProvider, typeId: String, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: typeId) else { return }
        if let url = item as? URL {
            copyAndStageFile(url: url, kind: "file", mimeType: mimeForURL(url), inboxDir: inboxDir)
        } else if let data = item as? Data {
            let uuid = UUID().uuidString
            let ext = UTType(typeId)?.preferredFilenameExtension ?? "bin"
            let payloadName = "payload_\(uuid).\(ext)"
            let payloadURL = inboxDir.appendingPathComponent(payloadName)
            guard (try? data.write(to: payloadURL, options: .atomic)) != nil else { return }
            writeManifest(
                ShareInboxEnvelope(
                    kind: "file",
                    filename: "attachment_\(uuid.prefix(8)).\(ext)",
                    mimeType: UTType(typeId)?.preferredMIMEType ?? "application/octet-stream",
                    text: nil,
                    relativePayloadPath: payloadName,
                    createdAtMs: nowMs()
                ),
                inboxDir: inboxDir
            )
        }
    }

    private func copyAndStageFile(url: URL, kind: String, mimeType: String, inboxDir: URL) {
        let uuid = UUID().uuidString
        let cleanLast = url.lastPathComponent.isEmpty ? "shared.bin" : url.lastPathComponent
        let payloadName = "payload_\(uuid)_\(cleanLast)"
        let payloadURL = inboxDir.appendingPathComponent(payloadName)
        let accessed = url.startAccessingSecurityScopedResource()
        defer {
            if accessed { url.stopAccessingSecurityScopedResource() }
        }
        guard (try? FileManager.default.copyItem(at: url, to: payloadURL)) != nil else { return }
        writeManifest(
            ShareInboxEnvelope(
                kind: kind,
                filename: cleanLast,
                mimeType: mimeType,
                text: nil,
                relativePayloadPath: payloadName,
                createdAtMs: nowMs()
            ),
            inboxDir: inboxDir
        )
    }

    private func writeManifest(_ envelope: ShareInboxEnvelope, inboxDir: URL) {
        let uuid = UUID().uuidString
        let manifestName = String(format: "manifest_%013lld_%@.json", envelope.createdAtMs, uuid)
        let manifestURL = inboxDir.appendingPathComponent(manifestName)
        guard let encoded = try? JSONEncoder().encode(envelope) else { return }
        try? encoded.write(to: manifestURL, options: .atomic)
    }

    private func mimeForURL(_ url: URL) -> String {
        let ext = url.pathExtension
        if !ext.isEmpty, let ut = UTType(filenameExtension: ext), let mime = ut.preferredMIMEType {
            return mime
        }
        return "application/octet-stream"
    }

    private func nowMs() -> Int64 {
        Int64(Date().timeIntervalSince1970 * 1000.0)
    }
}
#endif
