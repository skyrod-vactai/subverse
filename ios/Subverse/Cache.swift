import Foundation

/// Unpacks bundled `kcats` stdlib cache blobs and `graph_node` JSON schemas into
/// an app-writable container (preferring the shared App Group container when
/// signed, and falling back to Application Support on unsigned Simulator builds).
final class SubverseCache {
    static let appGroupIdentifier = "group.org.skyrod.subverse"

    let rootDir: URL
    let dataDir: URL
    let schemasDir: URL
    let dbURL: URL
    let sharedInboxDir: URL

    init(fileManager: FileManager = .default) {
        let baseDir: URL
        if let groupURL = fileManager.containerURL(forSecurityApplicationGroupIdentifier: Self.appGroupIdentifier) {
            baseDir = groupURL.appendingPathComponent("Subverse", isDirectory: true)
        } else {
            let appSupport = fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
            baseDir = appSupport.appendingPathComponent("Subverse", isDirectory: true)
        }

        self.rootDir = baseDir
        self.dataDir = baseDir.appendingPathComponent("data_store", isDirectory: true)
        self.schemasDir = baseDir.appendingPathComponent("schemas", isDirectory: true)
        self.dbURL = baseDir.appendingPathComponent("subverse.db", isDirectory: false)
        self.sharedInboxDir = baseDir.appendingPathComponent("shared_inbox", isDirectory: true)
    }

    func prepare(bundle: Bundle = .main, fileManager: FileManager = .default) {
        for dir in [rootDir, dataDir, schemasDir, sharedInboxDir] {
            try? fileManager.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        excludeFromBackup(url: rootDir)

        // Content-stamped kcats stdlib cache sync
        let bundledStamp: String = {
            guard let stampURL = bundle.url(forResource: "cache_stamp", withExtension: "txt"),
                  let raw = try? String(contentsOf: stampURL, encoding: .utf8) else {
                return "v1"
            }
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? "v1" : trimmed
        }()

        let localStampURL = dataDir.appendingPathComponent(".cache_stamp", isDirectory: false)
        let currentStamp = (try? String(contentsOf: localStampURL, encoding: .utf8))?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        if currentStamp != bundledStamp,
           let bundledCacheDir = bundle.resourceURL?.appendingPathComponent("cache", isDirectory: true),
           fileManager.fileExists(atPath: bundledCacheDir.path) {
            copyDirectoryContents(from: bundledCacheDir, to: dataDir, fileManager: fileManager)
            try? bundledStamp.write(to: localStampURL, atomically: true, encoding: .utf8)
        }

        // Always keep core graph_node JSON schemas synced (~50 KB)
        if let bundledSchemasDir = bundle.resourceURL?.appendingPathComponent("schemas", isDirectory: true),
           fileManager.fileExists(atPath: bundledSchemasDir.path) {
            copyDirectoryContents(from: bundledSchemasDir, to: schemasDir, fileManager: fileManager)
        }
    }

    private func copyDirectoryContents(from sourceDir: URL, to targetDir: URL, fileManager: FileManager) {
        try? fileManager.createDirectory(at: targetDir, withIntermediateDirectories: true)
        guard let entries = try? fileManager.contentsOfDirectory(
            at: sourceDir,
            includingPropertiesForKeys: [.isDirectoryKey],
            options: [.skipsHiddenFiles]
        ) else {
            return
        }
        for entry in entries {
            let dest = targetDir.appendingPathComponent(entry.lastPathComponent)
            let isDir = (try? entry.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            if isDir {
                copyDirectoryContents(from: entry, to: dest, fileManager: fileManager)
            } else {
                if fileManager.fileExists(atPath: dest.path) {
                    try? fileManager.removeItem(at: dest)
                }
                try? fileManager.copyItem(at: entry, to: dest)
            }
        }
    }

    private func excludeFromBackup(url: URL) {
        var mutableURL = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? mutableURL.setResourceValues(values)
    }
}
