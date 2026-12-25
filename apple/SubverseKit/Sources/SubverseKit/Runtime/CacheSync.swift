import Foundation

public struct SubversePaths: Sendable {
    public let dataDir: URL
    public let cacheDir: URL
    public let schemasDir: URL
    public let dbPath: URL

    public init(dataDir: URL, cacheDir: URL, schemasDir: URL, dbPath: URL) {
        self.dataDir = dataDir
        self.cacheDir = cacheDir
        self.schemasDir = schemasDir
        self.dbPath = dbPath
    }
}

/// Syncs bundled `kcats` stdlib cache blobs and `graph_node` JSON schemas into
/// Application Support when `cache_stamp.txt` changes (mirroring Android's `Cache.kt`).
public enum CacheSync {
    public static func prepareDefaultPaths(bundle: Bundle = .main) throws -> SubversePaths {
        let fm = FileManager.default
        let appSupport = try fm.url(
            for: .applicationSupportDirectory,
            in: .userDomainMask,
            appropriateFor: nil,
            create: true
        )
        let dataDir = appSupport.appendingPathComponent("Subverse", isDirectory: true)
        try fm.createDirectory(at: dataDir, withIntermediateDirectories: true)

        let cacheDir = dataDir.appendingPathComponent("cache", isDirectory: true)
        let schemasDir = dataDir.appendingPathComponent("schemas", isDirectory: true)
        let dbPath = dataDir.appendingPathComponent("subverse.db", isDirectory: false)

        let stampFile = dataDir.appendingPathComponent("cache_stamp.txt")
        let bundledStamp = bundle.url(forResource: "cache_stamp", withExtension: "txt")
            .flatMap { try? String(contentsOf: $0, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines) }
        let installedStamp = try? String(contentsOf: stampFile, encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let needsAssetSync = bundledStamp == nil
            || bundledStamp != installedStamp
            || !fm.fileExists(atPath: cacheDir.path)
            || !fm.fileExists(atPath: schemasDir.path)

        if let bundledCache = bundle.url(forResource: "cache", withExtension: nil) {
            if needsAssetSync {
                try replaceDirectory(at: cacheDir, copyingFrom: bundledCache)
            }
        } else if !fm.fileExists(atPath: cacheDir.path) {
            try fm.createDirectory(at: cacheDir, withIntermediateDirectories: true)
        }

        if let bundledSchemas = bundle.url(forResource: "schemas", withExtension: nil) {
            if needsAssetSync {
                try replaceDirectory(at: schemasDir, copyingFrom: bundledSchemas)
            }
        } else if !fm.fileExists(atPath: schemasDir.path) {
            try fm.createDirectory(at: schemasDir, withIntermediateDirectories: true)
        }

        if needsAssetSync, let bundledStamp {
            try bundledStamp.write(to: stampFile, atomically: true, encoding: .utf8)
        }

        // Exclude local cache/DB blobs from iCloud device backups; the 12-word recovery phrase + encrypted Vault streams are canonical.
        var excludedDir = dataDir
        var resourceValues = URLResourceValues()
        resourceValues.isExcludedFromBackup = true
        try? excludedDir.setResourceValues(resourceValues)

        return SubversePaths(
            dataDir: dataDir,
            cacheDir: cacheDir,
            schemasDir: schemasDir,
            dbPath: dbPath
        )
    }

    private static func replaceDirectory(at destination: URL, copyingFrom source: URL) throws {
        let fm = FileManager.default
        if fm.fileExists(atPath: destination.path) {
            try fm.removeItem(at: destination)
        }
        try fm.copyItem(at: source, to: destination)
    }
}
