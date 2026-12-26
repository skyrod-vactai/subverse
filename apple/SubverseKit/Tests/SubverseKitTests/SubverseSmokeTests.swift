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

    func testOnboardingLifecycleAndPersonas() throws {
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory.appendingPathComponent("subverse-m1-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: tempDir) }

        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let cacheDir = repoRoot.appendingPathComponent("apple/Resources/cache", isDirectory: true)
        let schemasDir = repoRoot.appendingPathComponent("apple/Resources/schemas", isDirectory: true)

        let host = ApplePlatformHost(secretStore: InMemorySecretStore())
        let node = SubverseNode.newUnprovisioned(
            cachePath: cacheDir.path,
            schemasPath: schemasDir.path,
            dbPath: tempDir.appendingPathComponent("subverse.db").path,
            deviceName: "Apple M1 Test",
            host: host
        )
        host.attach(node: node)

        // 1. Starts unprovisioned; collect entropy until ready
        var status = node.onboardingStatus()
        guard case .unprovisioned = status.stage else {
            return XCTFail("Expected .unprovisioned, got \(status.stage)")
        }
        for i in 0..<Int(status.entropyTarget + 8) {
            var val = UInt64(i * 7919)
            let bytes = Data(bytes: &val, count: MemoryLayout<UInt64>.size)
            status = node.recordUserEntropy(eventBytes: bytes, timestampNanos: UInt64(1_000_000 + i * 33_000))
            if status.entropyReady { break }
        }
        XCTAssertTrue(status.entropyReady)

        // 2. Generate 12-word seed -> AwaitingBackup
        let gen = node.generateOnboardingSeed()
        XCTAssertTrue(gen.ok, "generateOnboardingSeed failed: \(gen.errorMessage ?? "none")")
        status = node.onboardingStatus()
        guard case .awaitingBackup(let words, let idxA, let idxB) = status.stage else {
            return XCTFail("Expected .awaitingBackup, got \(status.stage)")
        }
        XCTAssertEqual(words.count, 12)

        // 3. Pass 2-word backup quiz -> AwaitingProfile
        let confirm = node.confirmSeedBackup(wordA: words[Int(idxA)], wordB: words[Int(idxB)])
        XCTAssertTrue(confirm.ok, "confirmSeedBackup failed: \(confirm.errorMessage ?? "none")")
        status = node.onboardingStatus()
        guard case .awaitingProfile(let rootAddr) = status.stage else {
            return XCTFail("Expected .awaitingProfile, got \(status.stage)")
        }
        XCTAssertFalse(rootAddr.isEmpty)

        // 4. Complete profile setup -> Ready
        let profile = node.completeProfileSetup(
            displayName: "Ada Lovelace",
            bio: "Analytical Engine Pioneer",
            checkedFields: [
                ProfileFieldItem(kind: .email, label: "Email", value: "ada@example.org", publishPublic: true)
            ],
            avatar: nil,
            privateShippingAddress: nil
        )
        XCTAssertTrue(profile.ok, "completeProfileSetup failed: \(profile.errorMessage ?? "none")")
        guard case .ready = node.onboardingStatus().stage else {
            return XCTFail("Expected .ready after profile setup")
        }
        XCTAssertEqual(node.publicIdentity().displayName, "Ada Lovelace")

        // 5. Mint a lazy anonymous persona and verify personas list grows
        let anon = node.createAnonymousPersonaAction(labelHint: nil)
        XCTAssertTrue(anon.ok)
        XCTAssertGreaterThanOrEqual(node.personas().count, 2)
        XCTAssertTrue(node.activePersona().isAnonymous)

        // 6. Verify QR introduction & WeaveScopeView FFI flows
        let qrStage = node.startQrIntroWithChoice(choice: .existing(rootAddress: rootAddr))
        guard case .waitingForScan(_, let qrPayload, _) = qrStage else {
            return XCTFail("Expected .waitingForScan, got \(qrStage)")
        }
        XCTAssertFalse(qrPayload.isEmpty)
        node.cancelQrIntroduction()

        let scope = node.weaveScopeView(weaveId: "workspace")
        XCTAssertEqual(scope.weaveId, "workspace")
    }

    func testWorkbenchScannerAndStackOperations() throws {
        // 1. Verify KcatsDraftScanner prefix extraction across comments, strings, brackets, and #b64
        XCTAssertEqual(
            KcatsDraftScanner.scan(draftBeforeCursor: "1 2 ma"),
            KcatsDraftPrefixScan(inString: false, inComment: false, bracketDepth: 0, trailingPrefix: "ma")
        )
        XCTAssertEqual(
            KcatsDraftScanner.scan(draftBeforeCursor: "\"unclosed str"),
            KcatsDraftPrefixScan(inString: true, inComment: false, bracketDepth: 0, trailingPrefix: "")
        )
        XCTAssertEqual(
            KcatsDraftScanner.scan(draftBeforeCursor: ";; comment\n[1 2 ge"),
            KcatsDraftPrefixScan(inString: false, inComment: false, bracketDepth: 1, trailingPrefix: "ge")
        )
        XCTAssertEqual(
            KcatsDraftScanner.applyCompletion(to: "schemas gr", replacementWord: "graph-query"),
            "schemas graph-query "
        )
        XCTAssertEqual(KcatsDraftScanner.parseDraggedStackSlot("subverse-slot:3"), 3)
        XCTAssertFalse(
            KcatsDraftScanner.shouldShowKcatsWordHints(isWorkspace: false, hasLocalInput: true, isReplMode: false)
        )
        XCTAssertTrue(
            KcatsDraftScanner.shouldShowKcatsWordHints(isWorkspace: false, hasLocalInput: true, isReplMode: true)
        )
        XCTAssertTrue(
            KcatsDraftScanner.shouldShowKcatsWordHints(isWorkspace: false, hasLocalInput: false, isReplMode: false)
        )
        XCTAssertTrue(
            KcatsDraftScanner.shouldShowKcatsWordHints(isWorkspace: true, hasLocalInput: false, isReplMode: false)
        )

        // 2. Verify live stack operations, suggestions, completions, and history on SubverseNode
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory.appendingPathComponent("subverse-m3-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: tempDir) }

        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let cacheDir = repoRoot.appendingPathComponent("apple/Resources/cache", isDirectory: true)
        let schemasDir = repoRoot.appendingPathComponent("apple/Resources/schemas", isDirectory: true)

        let host = ApplePlatformHost(secretStore: InMemorySecretStore())
        let node = SubverseNode.newClean(
            cachePath: cacheDir.path,
            schemasPath: schemasDir.path,
            dbPath: tempDir.appendingPathComponent("subverse.db").path,
            deviceName: "Apple M3 Test",
            host: host
        )
        host.attach(node: node)

        // Push empty list (🔳) and string ("hello"), put ToS ("hello", slot 0) into container (🔳, slot 1)
        XCTAssertTrue(node.evalKcats(weaveId: "workspace", code: "🔳 \"hello\"").ok)
        XCTAssertEqual(node.stackStrip().count, 2)
        let putOut = node.putInto(valueIdx: 0, containerIdx: 1)
        XCTAssertTrue(putOut.ok, "putInto failed: \(putOut.errorMessage ?? "none")")
        XCTAssertEqual(node.stackStrip().count, 1)
        XCTAssertNotNil(node.inspectSlot(index: 0))

        // Push a second item, reorder (#1 -> #0), then drop ToS
        XCTAssertTrue(node.evalKcats(weaveId: "workspace", code: "99").ok)
        XCTAssertEqual(node.stackStrip().first?.summary, "99")
        node.reorderStack(fromIdx: 0, toIdx: 1)
        XCTAssertEqual(node.stackStrip().last?.summary, "99")
        node.dropSlot(index: 0)
        XCTAssertEqual(node.stackStrip().count, 1)

        // Suggestions, token completions, and command history
        let sugg = node.suggestWordsForDraft(weaveId: "workspace", draftBeforeCursor: "")
        XCTAssertFalse(sugg.words.isEmpty)
        let comps = node.completeKcatsToken(weaveId: "workspace", prefix: "map", draftBeforeCursor: "map")
        XCTAssertFalse(comps.isEmpty)
        XCTAssertFalse(node.commandHistory().isEmpty)
    }
}
