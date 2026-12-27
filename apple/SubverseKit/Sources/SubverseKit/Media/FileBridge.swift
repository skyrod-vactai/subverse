import Foundation
import SwiftUI
import UniformTypeIdentifiers
@preconcurrency import SubverseCoreFFI

#if os(iOS)
import QuickLook
import UIKit
#elseif os(macOS)
import AppKit
#endif

/// `FileDocument` wrapper allowing SwiftUI `.fileExporter` to save any exported `FileAttachment` copy.
public struct BinaryExportDocument: FileDocument, Sendable {
    public static let readableContentTypes: [UTType] = [.data, .item]

    public let data: Data

    public init(data: Data) {
        self.data = data
    }

    public init(configuration: ReadConfiguration) throws {
        self.data = configuration.file.regularFileContents ?? Data()
    }

    public func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

public struct PendingFileSave: Identifiable, Sendable {
    public let id = UUID()
    public let document: BinaryExportDocument
    public let filename: String
    public let contentType: UTType

    public init(data: Data, filename: String, mimeType: String) {
        self.document = BinaryExportDocument(data: data)
        self.filename = filename.isEmpty ? "attachment.bin" : filename
        let ext = (filename as NSString).pathExtension
        if !ext.isEmpty, let byExt = UTType(filenameExtension: ext) {
            self.contentType = byExt
        } else if !mimeType.isEmpty, let byMime = UTType(mimeType: mimeType) {
            self.contentType = byMime
        } else {
            self.contentType = .data
        }
    }
}

public struct QuickLookFileItem: Identifiable, Sendable {
    public let id = UUID()
    public let url: URL
    public let filename: String

    public init(url: URL, filename: String) {
        self.url = url
        self.filename = filename
    }
}

/// Enforces Subverse's executable/script `openBlocked` guard before handing an exported file URL
/// to QuickLook (iOS/iPadOS) or `NSWorkspace.shared.open` (macOS).
public enum FileOpenBridge {
    public static func validateSafeToOpen(_ result: ExportedFileResult) -> Result<URL, FileOpenError> {
        if result.openBlocked {
            let reason = result.openBlockReason
                ?? "Executable and script files cannot be opened directly. Use Save Copy instead."
            return .failure(.blocked(reason))
        }
        guard result.ok, let path = result.path, !path.isEmpty else {
            return .failure(.exportFailed(result.errorMessage ?? "Unable to export file from local store."))
        }
        return .success(URL(fileURLWithPath: path))
    }

    #if os(macOS)
    @MainActor
    public static func openOnMac(_ url: URL) -> Bool {
        NSWorkspace.shared.open(url)
    }
    #endif
}

public enum FileOpenError: LocalizedError, Equatable, Sendable {
    case blocked(String)
    case exportFailed(String)

    public var errorDescription: String? {
        switch self {
        case .blocked(let reason): return reason
        case .exportFailed(let msg): return msg
        }
    }
}

#if os(iOS)
/// Native QuickLook preview sheet for safe Stack-exported `FileAttachment`s on iPhone & iPad.
public struct QuickLookPreviewSheet: View {
    public let item: QuickLookFileItem
    @Environment(\.dismiss) private var dismiss

    public init(item: QuickLookFileItem) {
        self.item = item
    }

    public var body: some View {
        NavigationStack {
            QuickLookRepresentable(url: item.url)
                .ignoresSafeArea(edges: .bottom)
                .navigationTitle(item.filename)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Done") { dismiss() }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        ShareLink(item: item.url)
                    }
                }
        }
    }
}

private struct QuickLookRepresentable: UIViewControllerRepresentable {
    let url: URL

    func makeCoordinator() -> Coordinator {
        Coordinator(url: url)
    }

    func makeUIViewController(context: Context) -> QLPreviewController {
        let controller = QLPreviewController()
        controller.dataSource = context.coordinator
        return controller
    }

    func updateUIViewController(_ uiViewController: QLPreviewController, context: Context) {
        context.coordinator.url = url
        uiViewController.reloadData()
    }

    final class Coordinator: NSObject, QLPreviewControllerDataSource {
        var url: URL

        init(url: URL) {
            self.url = url
        }

        func numberOfPreviewItems(in controller: QLPreviewController) -> Int {
            1
        }

        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> any QLPreviewItem {
            url as NSURL
        }
    }
}
#endif
