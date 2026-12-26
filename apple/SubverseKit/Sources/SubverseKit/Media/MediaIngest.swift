import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
@preconcurrency import SubverseCoreFFI

public struct PreparedImageUpload: Equatable, Sendable {
    public let filename: String
    public let mimeType: String
    public let width: UInt32
    public let height: UInt32
    public let bytes: Data

    public init(filename: String, mimeType: String, width: UInt32, height: UInt32, bytes: Data) {
        self.filename = filename
        self.mimeType = mimeType
        self.width = width
        self.height = height
        self.bytes = bytes
    }
}

/// Cross-platform media and file ingestion router matching Desktop & Android rules,
/// plus automatic HEIC/HEIF/RAW → JPEG transcode & 1280px / 512 KB downscaling via `ImageIO`.
public enum MediaIngest {
    public static let maxImageDimension: Int = 1280
    public static let maxPassthroughBytes: Int = 512 * 1024
    public static let jpegCompressionQuality: Double = 0.85

    /// Inspects `data` with `ImageIO`. If it is a raster image (excluding PDF/SVG),
    /// returns cross-platform safe bytes (always transcoding HEIC/HEIF/TIFF/RAW/BMP to JPEG
    /// and downscaling images exceeding `1280 px` or `512 KB`).
    public static func prepareImageIfRaster(
        filename: String,
        mimeHint: String? = nil,
        data: Data
    ) -> PreparedImageUpload? {
        guard !data.isEmpty else { return nil }
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              CGImageSourceGetCount(source) > 0,
              let utiCF = CGImageSourceGetType(source)
        else {
            return nil
        }

        let utiString = utiCF as String
        guard let utType = UTType(utiString),
              utType.conforms(to: .image),
              !utType.conforms(to: .pdf),
              !utType.conforms(to: .svg)
        else {
            return nil
        }

        let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        let rawW = (props?[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue ?? 0
        let rawH = (props?[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue ?? 0
        let orientation = (props?[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1

        // Preserve upright, compact web-universal formats without re-encoding loss
        let passthroughMime: String? = {
            if utType.conforms(to: .jpeg) { return "image/jpeg" }
            if utType.conforms(to: .png) { return "image/png" }
            if utType.conforms(to: .gif) { return "image/gif" }
            if utType.conforms(to: .webP) { return "image/webp" }
            return nil
        }()

        let maxSide = max(rawW, rawH)
        if let mime = passthroughMime,
           rawW > 0,
           rawH > 0,
           maxSide <= maxImageDimension,
           data.count <= maxPassthroughBytes,
           orientation == 1
        {
            return PreparedImageUpload(
                filename: normalizedFilename(filename, defaultStem: "image", forceExtension: nil),
                mimeType: mime,
                width: UInt32(rawW),
                height: UInt32(rawH),
                bytes: data
            )
        }

        // Transcode (HEIC/HEIF/RAW/TIFF/BMP or rotated EXIF) and/or downscale >1280px to upright JPEG q85
        var thumbOpts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true
        ]
        if maxSide > maxImageDimension || maxSide == 0 {
            thumbOpts[kCGImageSourceThumbnailMaxPixelSize] = maxImageDimension
        }

        guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbOpts as CFDictionary) else {
            return nil
        }

        let outData = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(
            outData as CFMutableData,
            UTType.jpeg.identifier as CFString,
            1,
            nil
        ) else {
            return nil
        }
        let encodeOpts: [CFString: Any] = [
            kCGImageDestinationLossyCompressionQuality: jpegCompressionQuality
        ]
        CGImageDestinationAddImage(dest, cgImage, encodeOpts as CFDictionary)
        guard CGImageDestinationFinalize(dest) else {
            return nil
        }

        let jpgName = normalizedFilename(filename, defaultStem: "photo", forceExtension: "jpg")
        return PreparedImageUpload(
            filename: jpgName,
            mimeType: "image/jpeg",
            width: UInt32(cgImage.width),
            height: UInt32(cgImage.height),
            bytes: outData as Data
        )
    }

    /// Routes any local/dropped/shared file bytes into the appropriate `SubverseNode` ingest method:
    /// 1. `.vcf` / `text/vcard` → `ingestSharedVcard`
    /// 2. `.ics` / `text/calendar` → `ingestSharedIcal`
    /// 3. Raster image (incl. HEIC → JPEG transcode) → `ingestSharedImage`
    /// 4. Everything else (`.md` → `Document`, arbitrary binary → `FileAttachment`) → `ingestFileAttachment`
    public static func ingestSmart(
        node: SubverseNode,
        filename: String,
        mimeHint: String? = nil,
        data: Data
    ) -> (outcome: EvalOutcome, kindLabel: String) {
        let cleanName = filename.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "attachment.bin"
            : filename.trimmingCharacters(in: .whitespacesAndNewlines)
        let ext = (cleanName as NSString).pathExtension.lowercased()
        let mimeLower = (mimeHint ?? "").lowercased()

        if ext == "vcf" || ext == "vcard" || mimeLower.contains("vcard") {
            if let text = String(data: data, encoding: .utf8), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                let out = node.ingestSharedVcard(vcfText: text)
                return (out, "Contact")
            }
        }

        if ext == "ics" || ext == "ical" || mimeLower.contains("text/calendar") {
            if let text = String(data: data, encoding: .utf8), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                let out = node.ingestSharedIcal(icsText: text)
                return (out, "Calendar Event")
            }
        }

        if let prepared = prepareImageIfRaster(filename: cleanName, mimeHint: mimeHint, data: data) {
            let out = node.ingestSharedImage(
                filename: prepared.filename,
                mimeType: prepared.mimeType,
                width: prepared.width,
                height: prepared.height,
                imageBytes: prepared.bytes
            )
            return (out, "Image")
        }

        let out = node.ingestFileAttachment(
            filename: cleanName,
            mimeType: mimeHint ?? "",
            fileBytes: data
        )
        let topType = node.stackStrip().first?.typeName ?? "File"
        return (out, topType)
    }

    public static func normalizedFilename(_ raw: String, defaultStem: String, forceExtension: String?) -> String {
        let base = (raw as NSString).lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
        let stemRaw = (base as NSString).deletingPathExtension
        let stem = stemRaw.isEmpty ? defaultStem : stemRaw
        if let forced = forceExtension, !forced.isEmpty {
            return "\(stem).\(forced)"
        }
        let existingExt = (base as NSString).pathExtension
        if existingExt.isEmpty {
            return stem
        }
        return "\(stem).\(existingExt)"
    }
}
