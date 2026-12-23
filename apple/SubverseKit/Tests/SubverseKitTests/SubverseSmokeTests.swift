import Foundation
import XCTest
@testable import SubverseCoreFFI
@testable import SubverseKit

final class SubverseSmokeTests: XCTestCase {
    func testBootSubverseNodeAndEvalKcats() throws {
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory.appendingPathComponent("subverse-smoke-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: tempDir) }

        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // SubverseKitTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // SubverseKit
            .deletingLastPathComponent() // apple
            .deletingLastPathComponent() // subverse

        let cacheDir = repoRoot.appendingPathComponent("apple/Resources/cache", isDirectory: true)
        let schemasDir = repoRoot.appendingPathComponent("apple/Resources/schemas", isDirectory: true)
        XCTAssertTrue(fm.fileExists(atPath: cacheDir.path), "Expected synced kcats cache at \(cacheDir.path)")
        XCTAssertTrue(fm.fileExists(atPath: schemasDir.path), "Expected synced schemas at \(schemasDir.path)")

        let store = InMemorySecretStore()
        let host = ApplePlatformHost(secretStore: store)

        // Verify device-local secret round-trip & OS CSPRNG
        let entropy = host.osEntropy(numBytes: 32)
        XCTAssertEqual(entropy.count, 32)
        XCTAssertTrue(host.secureSet(key: "smoke_key", value: Data("hello".utf8)))
        XCTAssertEqual(host.secureGet(key: "smoke_key"), Data("hello".utf8))

        // Boot clean SubverseNode over UniFFI
        let dbPath = tempDir.appendingPathComponent("subverse.db").path
        let node = SubverseNode.newClean(
            cachePath: cacheDir.path,
            schemasPath: schemasDir.path,
            dbPath: dbPath,
            deviceName: "Apple Smoke Test",
            host: host
        )
        host.attach(node: node)

        let id = node.publicIdentity()
        XCTAssertFalse(id.address.isEmpty, "Clean node should provision a root address")

        let mesh = node.peerMeshStatus()
        XCTAssertFalse(mesh.peerId.isEmpty, "Node should have a libp2p peer ID")

        let portrait = visualHashPortrait(id: id.address)
        XCTAssertNotEqual(portrait.bgArgb, 0, "VisualHash portrait should have non-zero bgArgb")
        XCTAssertEqual(portrait, visualHashPortrait(id: id.address), "VisualHash portrait should be deterministic")

        let eval = node.evalKcats(weaveId: "workspace", code: "21 21 +")
        XCTAssertTrue(eval.ok, "kcats eval failed: \(eval.errorMessage ?? "none")")
        XCTAssertEqual(eval.stackDepth, 1)
        XCTAssertEqual(node.stackStrip().first?.summary, "42")
    }
}
