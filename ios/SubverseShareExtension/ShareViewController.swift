import Foundation
import UIKit
import UniformTypeIdentifiers

/// App Extension entry point for "Send to Subverse" in the iOS/iPadOS system Share Sheet.
/// Stages shared text, URLs, vCards, images, and files into the shared App Group inbox
/// (`group.org.skyrod.subverse/Subverse/shared_inbox/`) for atomic ingestion by `SubverseRuntime`.
final class ShareViewController: UIViewController {
    private static let appGroupIdentifier = "group.org.skyrod.subverse"

    private struct StagedEnvelope: Codable {
        let kind: String
        let filename: String?
        let mimeType: String?
        let text: String?
        let relativePayloadPath: String?
        let imageWidth: UInt32?
        let imageHeight: UInt32?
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
        let inboxDir = groupRoot
            .appendingPathComponent("Subverse", isDirectory: true)
            .appendingPathComponent("shared_inbox", isDirectory: true)
        try? FileManager.default.createDirectory(at: inboxDir, withIntermediateDirectories: true)

        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        let providers = items.flatMap { $0.attachments ?? [] }

        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.vCard.identifier) {
                await stageVCard(provider, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier("public.calendar-event")
                || provider.hasItemConformingToTypeIdentifier("com.apple.ical.ics")
            {
                await stageICal(provider, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
                await stageImage(provider, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                await stageFile(provider, typeId: UTType.fileURL.identifier, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
                await stageURL(provider, inboxDir: inboxDir)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) {
                await stageText(provider, inboxDir: inboxDir)
            } else if let firstType = provider.registeredTypeIdentifiers.first {
                await stageFile(provider, typeId: firstType, inboxDir: inboxDir)
            }
        }
    }

    private func stageText(_ provider: NSItemProvider, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier) else {
            return
        }
        let text: String?
        if let s = item as? String {
            text = s
        } else if let data = item as? Data {
            text = String(data: data, encoding: .utf8)
        } else {
            text = nil
        }
        guard let text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        writeManifest(
            StagedEnvelope(
                kind: "text",
                filename: nil,
                mimeType: "text/plain",
                text: text,
                relativePayloadPath: nil,
                imageWidth: nil,
                imageHeight: nil
            ),
            inboxDir: inboxDir
        )
    }

    private func stageURL(_ provider: NSItemProvider, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: UTType.url.identifier) else {
            return
        }
        if let url = item as? URL {
            if url.isFileURL {
                copyAndWriteFile(url: url, kind: "file", mimeType: mimeForURL(url), inboxDir: inboxDir)
            } else {
                writeManifest(
                    StagedEnvelope(
                        kind: "text",
                        filename: nil,
                        mimeType: "text/plain",
                        text: url.absoluteString,
                        relativePayloadPath: nil,
                        imageWidth: nil,
                        imageHeight: nil
                    ),
                    inboxDir: inboxDir
                )
            }
        }
    }

    private func stageVCard(_ provider: NSItemProvider, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: UTType.vCard.identifier) else {
            return
        }
        let vcfText: String?
        if let data = item as? Data {
            vcfText = String(data: data, encoding: .utf8)
        } else if let url = item as? URL {
            vcfText = try? String(contentsOf: url, encoding: .utf8)
        } else if let s = item as? String {
            vcfText = s
        } else {
            vcfText = nil
        }
        guard let vcfText, !vcfText.isEmpty else { return }
        writeManifest(
            StagedEnvelope(
                kind: "vcard",
                filename: "contact.vcf",
                mimeType: "text/x-vcard",
                text: vcfText,
                relativePayloadPath: nil,
                imageWidth: nil,
                imageHeight: nil
            ),
            inboxDir: inboxDir
        )
    }

    private func stageICal(_ provider: NSItemProvider, inboxDir: URL) async {
        let typeId = provider.hasItemConformingToTypeIdentifier("public.calendar-event")
            ? "public.calendar-event"
            : "com.apple.ical.ics"
        guard let item = try? await provider.loadItem(forTypeIdentifier: typeId) else {
            return
        }
        let icsText: String?
        if let data = item as? Data {
            icsText = String(data: data, encoding: .utf8)
        } else if let url = item as? URL {
            icsText = try? String(contentsOf: url, encoding: .utf8)
        } else if let s = item as? String {
            icsText = s
        } else {
            icsText = nil
        }
        guard let icsText, !icsText.isEmpty else { return }
        writeManifest(
            StagedEnvelope(
                kind: "ical",
                filename: "event.ics",
                mimeType: "text/calendar",
                text: icsText,
                relativePayloadPath: nil,
                imageWidth: nil,
                imageHeight: nil
            ),
            inboxDir: inboxDir
        )
    }

    private func stageImage(_ provider: NSItemProvider, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: UTType.image.identifier) else {
            return
        }
        let id = UUID().uuidString
        let payloadName = "payload_\(id).jpg"
        let payloadURL = inboxDir.appendingPathComponent(payloadName)

        if let url = item as? URL, let data = try? Data(contentsOf: url) {
            let img = UIImage(data: data)
            try? data.write(to: payloadURL, options: .atomic)
            writeManifest(
                StagedEnvelope(
                    kind: "image",
                    filename: url.lastPathComponent,
                    mimeType: mimeForURL(url),
                    text: nil,
                    relativePayloadPath: payloadName,
                    imageWidth: img.map { UInt32($0.size.width * $0.scale) },
                    imageHeight: img.map { UInt32($0.size.height * $0.scale) }
                ),
                inboxDir: inboxDir
            )
        } else if let img = item as? UIImage, let jpeg = img.jpegData(compressionQuality: 0.92) {
            try? jpeg.write(to: payloadURL, options: .atomic)
            writeManifest(
                StagedEnvelope(
                    kind: "image",
                    filename: "shared_\(id.prefix(8)).jpg",
                    mimeType: "image/jpeg",
                    text: nil,
                    relativePayloadPath: payloadName,
                    imageWidth: UInt32(img.size.width * img.scale),
                    imageHeight: UInt32(img.size.height * img.scale)
                ),
                inboxDir: inboxDir
            )
        }
    }

    private func stageFile(_ provider: NSItemProvider, typeId: String, inboxDir: URL) async {
        guard let item = try? await provider.loadItem(forTypeIdentifier: typeId) else {
            return
        }
        if let url = item as? URL {
            copyAndWriteFile(url: url, kind: "file", mimeType: mimeForURL(url), inboxDir: inboxDir)
        } else if let data = item as? Data {
            let id = UUID().uuidString
            let payloadName = "payload_\(id).bin"
            let payloadURL = inboxDir.appendingPathComponent(payloadName)
            try? data.write(to: payloadURL, options: .atomic)
            writeManifest(
                StagedEnvelope(
                    kind: "file",
                    filename: "attachment_\(id.prefix(8)).bin",
                    mimeType: UTType(typeId)?.preferredMIMEType ?? "application/octet-stream",
                    text: nil,
                    relativePayloadPath: payloadName,
                    imageWidth: nil,
                    imageHeight: nil
                ),
                inboxDir: inboxDir
            )
        }
    }

    private func copyAndWriteFile(url: URL, kind: String, mimeType: String, inboxDir: URL) {
        let id = UUID().uuidString
        let payloadName = "payload_\(id)_\(url.lastPathComponent)"
        let payloadURL = inboxDir.appendingPathComponent(payloadName)
        let accessed = url.startAccessingSecurityScopedResource()
        defer {
            if accessed {
                url.stopAccessingSecurityScopedResource()
            }
        }
        guard (try? FileManager.default.copyItem(at: url, to: payloadURL)) != nil else {
            return
        }
        writeManifest(
            StagedEnvelope(
                kind: kind,
                filename: url.lastPathComponent,
                mimeType: mimeType,
                text: nil,
                relativePayloadPath: payloadName,
                imageWidth: nil,
                imageHeight: nil
            ),
            inboxDir: inboxDir
        )
    }

    private func writeManifest(_ envelope: StagedEnvelope, inboxDir: URL) {
        guard let json = try? JSONEncoder().encode(envelope) else { return }
        let stamp = Int64(Date().timeIntervalSince1970 * 1000.0)
        let url = inboxDir.appendingPathComponent("item_\(stamp)_\(UUID().uuidString).json")
        try? json.write(to: url, options: .atomic)
    }

    private func mimeForURL(_ url: URL) -> String {
        if let ut = UTType(filenameExtension: url.pathExtension),
           let mime = ut.preferredMIMEType {
            return mime
        }
        return "application/octet-stream"
    }
}
