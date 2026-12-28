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
        XCTAssertEqual(KcatsDraftScanner.applyBracketPairing(previous: "", incoming: "["), "[]")
        XCTAssertEqual(KcatsDraftScanner.applyBracketPairing(previous: "[]", incoming: "]"), "")
        XCTAssertEqual(KcatsDraftScanner.applyBracketPairing(previous: "[]", incoming: "["), "")
        XCTAssertEqual(KcatsDraftScanner.applyBracketPairing(previous: "[[]]", incoming: "[]]"), "[]")
        XCTAssertEqual(KcatsDraftScanner.applyBracketPairing(previous: "\"", incoming: "\"["), "\"[")
        XCTAssertEqual(KcatsDraftScanner.applyBracketPairing(previous: "\"[]\"", incoming: "\"]\""), "\"]\"")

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

    func testMilestone4MediaDocumentsAttachmentsAndThreading() throws {
        // 1. Pure VoicePlayer & MarkdownInlineLinkCodec helpers
        XCTAssertEqual(VoicePlayer.nextSpeed(1.0), 1.5)
        XCTAssertEqual(VoicePlayer.nextSpeed(1.5), 2.0)
        XCTAssertEqual(VoicePlayer.nextSpeed(2.0), 1.0)
        XCTAssertEqual(VoicePlayer.resampleWaveform(Data([0, 64, 128, 255]), barCount: 48).count, 48)

        let cite = MdLink.subverseCitation(targetId: "doc-123", streamId: "stream-abc", itemHandle: "h-1")
        let encodedCite = try XCTUnwrap(MarkdownInlineLinkCodec.encode(cite))
        XCTAssertEqual(MarkdownInlineLinkCodec.decode(encodedCite), cite)

        let anchor = MdLink.internalAnchor(anchor: "overview")
        let encodedAnchor = try XCTUnwrap(MarkdownInlineLinkCodec.encode(anchor))
        XCTAssertEqual(MarkdownInlineLinkCodec.decode(encodedAnchor), anchor)

        // 2. Live SubverseNode Milestone 4 round-trips: Voice Note FLAC, Image downscale, FileAttachment openBlocked, Document + Citations, Threading
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory.appendingPathComponent("subverse-m4-\(UUID().uuidString)", isDirectory: true)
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
            deviceName: "Apple M4 Test",
            host: host
        )
        host.attach(node: node)

        // 2a. Voice Note 16 kHz mono PCM -> FLAC blob + readAudioBytes
        let sampleCount = 16_000 // 1.0 second
        let sineSamples: [Int16] = (0..<sampleCount).map { i in
            let phase = 2.0 * Double.pi * 440.0 * Double(i) / 16_000.0
            return Int16((sin(phase) * 12_000.0).rounded())
        }
        let voiceOut = node.ingestVoiceNotePcm(title: "Test Voice", sampleRate: 16_000, samplesI16: sineSamples)
        XCTAssertTrue(voiceOut.ok, "ingestVoiceNotePcm failed: \(voiceOut.errorMessage ?? "none")")
        let voiceTree = try XCTUnwrap(node.inspectSlot(index: 0))
        let voiceRoot = try XCTUnwrap(voiceTree.nodes.first(where: { $0.id == voiceTree.root }))
        let voiceHandle = try XCTUnwrap(voiceRoot.itemHandle)
        let flacBytes = try XCTUnwrap(node.readAudioBytes(itemHandle: voiceHandle))
        XCTAssertGreaterThan(flacBytes.count, 4)
        XCTAssertEqual(String(data: flacBytes.prefix(4), encoding: .ascii), "fLaC")

        // 2b. Oversized raster image (1600x1000) -> downscaled to <=1280px JPEG via MediaIngest
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let ctx = try XCTUnwrap(
            CGContext(
                data: nil,
                width: 1600,
                height: 1000,
                bitsPerComponent: 8,
                bytesPerRow: 0,
                space: colorSpace,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        )
        ctx.setFillColor(red: 0.2, green: 0.5, blue: 0.8, alpha: 1.0)
        ctx.fill(CGRect(x: 0, y: 0, width: 1600, height: 1000))
        let cgImg = try XCTUnwrap(ctx.makeImage())
        let tiffData = NSMutableData()
        let tiffDest = try XCTUnwrap(CGImageDestinationCreateWithData(tiffData as CFMutableData, "public.tiff" as CFString, 1, nil))
        CGImageDestinationAddImage(tiffDest, cgImg, nil)
        XCTAssertTrue(CGImageDestinationFinalize(tiffDest))

        let prepared = try XCTUnwrap(MediaIngest.prepareImageIfRaster(filename: "camera_raw.tiff", data: tiffData as Data))
        XCTAssertEqual(prepared.mimeType, "image/jpeg")
        XCTAssertEqual(prepared.filename, "camera_raw.jpg")
        XCTAssertLessThanOrEqual(max(prepared.width, prepared.height), 1280)

        let (imgOut, imgKind) = MediaIngest.ingestSmart(node: node, filename: "camera_raw.tiff", data: tiffData as Data)
        XCTAssertTrue(imgOut.ok)
        XCTAssertEqual(imgKind, "Image")

        // 2c. Markdown Document embedding Stack image snippet + previewMarkdownDraft
        let imgSnippet = try XCTUnwrap(node.stackSlotMarkdownSnippet(index: 0))
        XCTAssertTrue(imgSnippet.contains("subverse:"))
        let docBody = "# Field Report\n\nIntro paragraph.\n\n\(imgSnippet)\n\n## Details\n\nJump to [Field Report](#field-report)."
        let preview = node.previewMarkdownDraft(title: "Field Report", summary: "Summary", markdownBody: docBody)
        XCTAssertFalse(preview.nodes.isEmpty)

        let docOut = node.createDocumentToStack(title: "Field Report", summary: "Summary", markdownBody: docBody)
        XCTAssertTrue(docOut.ok, "createDocumentToStack failed: \(docOut.errorMessage ?? "none")")
        let docTree = try XCTUnwrap(node.inspectSlot(index: 0))
        let docRoot = try XCTUnwrap(docTree.nodes.first(where: { $0.id == docTree.root }))
        let docHandle = try XCTUnwrap(docRoot.itemHandle)
        let docId = try XCTUnwrap(docRoot.itemId)

        // 2d. Executable script FileAttachment -> openBlocked enforced by FileOpenBridge, while Save Copy succeeds
        let scriptBytes = Data("#!/bin/sh\necho hi\n".utf8)
        let (fileOut, _) = MediaIngest.ingestSmart(node: node, filename: "deploy.sh", data: scriptBytes)
        XCTAssertTrue(fileOut.ok)
        let fileTree = try XCTUnwrap(node.inspectSlot(index: 0))
        let fileRoot = try XCTUnwrap(fileTree.nodes.first(where: { $0.id == fileTree.root }))
        let fileHandle = try XCTUnwrap(fileRoot.itemHandle)

        let openExport = node.exportFileAttachment(itemHandle: fileHandle, forOpen: true)
        switch FileOpenBridge.validateSafeToOpen(openExport) {
        case .success:
            XCTFail("Expected executable .sh file to be blocked from direct open")
        case .failure(let err):
            if case .blocked = err {} else {
                XCTFail("Expected .blocked error, got \(err)")
            }
        }
        let saveExport = node.exportFileAttachment(itemHandle: fileHandle, forOpen: false)
        XCTAssertTrue(saveExport.ok)
        let savedPath = try XCTUnwrap(saveExport.path)
        XCTAssertEqual(try Data(contentsOf: URL(fileURLWithPath: savedPath)), scriptBytes)

        // 2e. Cross-stream Respond into a stream-backed Blog weave + inspectItemRelations
        let launchWeave = node.evalKcats(
            weaveId: "workspace",
            code: "\"Notes Blog\" stream 👥 weave"
        )
        XCTAssertTrue(launchWeave.ok, "Launching Notes Blog weave failed: \(launchWeave.errorMessage ?? "none")")
        // Drop weave handle (#0), leaving Notes Blog StreamIn pipe on ToS (#0)
        node.dropSlot(index: 0)
        let targets = node.responseTargetsForHandle(itemHandle: docHandle, activeWeaveId: nil)
        let streamTarget = try XCTUnwrap(
            targets.first(where: { $0.kind == "stack_stream" }),
            "Expected stack_stream response target"
        )
        let respOut = node.sendResponse(
            targetHandle: docHandle,
            destKind: streamTarget.kind,
            destId: streamTarget.targetId,
            text: "Looks great!",
            stackSlot: nil
        )
        XCTAssertTrue(respOut.ok, "sendResponse failed: \(respOut.errorMessage ?? "none")")
        var rels = node.inspectItemRelations(targetId: docId)
        for _ in 0..<25 where rels.responses.isEmpty {
            Thread.sleep(forTimeInterval: 0.02)
            rels = node.inspectItemRelations(targetId: docId)
        }
        XCTAssertEqual(rels.responses.count, 1)
    }

    func testMilestone6ShareInboxNotifyPolicyAndBackgroundSync() throws {
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory.appendingPathComponent("subverse-m6-\(UUID().uuidString)", isDirectory: true)
        let inboxDir = tempDir.appendingPathComponent("ShareInbox", isDirectory: true)
        try fm.createDirectory(at: inboxDir, withIntermediateDirectories: true)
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
            deviceName: "Apple M6 Test",
            host: host
        )
        host.attach(node: node)

        // 1. Stage text, vCard, iCalendar, and Markdown file envelopes into ShareInbox and drain them in order
        try ShareInboxDrainer.stage(
            envelope: ShareInboxEnvelope(kind: "text", mimeType: "text/plain", text: "Hello from iOS Share Sheet", createdAtMs: 1_000),
            in: inboxDir
        )
        let vcf = """
        BEGIN:VCARD
        VERSION:3.0
        FN:Grace Hopper
        EMAIL:grace@navy.mil
        END:VCARD
        """
        try ShareInboxDrainer.stage(
            envelope: ShareInboxEnvelope(kind: "vcard", filename: "grace.vcf", mimeType: "text/x-vcard", text: vcf, createdAtMs: 2_000),
            in: inboxDir
        )
        let ics = """
        BEGIN:VCALENDAR
        VERSION:2.0
        BEGIN:VEVENT
        UID:evt-m6-1
        DTSTART:20261226T150000Z
        DTEND:20261226T160000Z
        SUMMARY:Subverse P2P Sync Review
        END:VEVENT
        END:VCALENDAR
        """
        try ShareInboxDrainer.stage(
            envelope: ShareInboxEnvelope(kind: "ical", filename: "review.ics", mimeType: "text/calendar", text: ics, createdAtMs: 3_000),
            in: inboxDir
        )
        try ShareInboxDrainer.stage(
            envelope: ShareInboxEnvelope(kind: "file", filename: "shared_note.md", mimeType: "text/markdown", createdAtMs: 4_000),
            payloadData: Data("# Shared Markdown\n\nBody text.".utf8),
            in: inboxDir
        )

        let (ingestedCount, firstError) = ShareInboxDrainer.drain(inboxDirectory: inboxDir, node: node)
        XCTAssertNil(firstError)
        XCTAssertEqual(ingestedCount, 4)
        XCTAssertEqual(node.stackStrip().count, 4)
        XCTAssertEqual(node.stackStrip().first?.typeName, "Document")
        // Verify ShareInbox directory was completely cleaned up after draining
        let remaining = try fm.contentsOfDirectory(at: inboxDir, includingPropertiesForKeys: nil)
        XCTAssertTrue(remaining.isEmpty)

        // 2. Per-weave notify.kcats policy test & override
        XCTAssertTrue(node.evalKcats(weaveId: "workspace", code: "\"Alerts\" stream 👥 weave").ok)
        let alertsWeave = try XCTUnwrap(node.weaves().first(where: { $0.title == "Alerts" }))
        XCTAssertTrue(alertsWeave.notifyInherited)

        let report = node.testWeaveNotifyPolicy(weaveId: alertsWeave.weaveId, predicate: "🔳")
        XCTAssertTrue(report.valid)
        let setOut = node.setWeaveNotifyPolicy(weaveId: alertsWeave.weaveId, predicate: "🔳")
        XCTAssertTrue(setOut.ok)
        let updatedAlerts = try XCTUnwrap(node.weaves().first(where: { $0.weaveId == alertsWeave.weaveId }))
        XCTAssertFalse(updatedAlerts.notifyInherited)
        XCTAssertTrue(node.setWeaveNotifyPolicy(weaveId: alertsWeave.weaveId, predicate: nil).ok)

        // 3. Background sync hook + OS PIM status check
        _ = node.syncOnceForBackground(waitMs: 50)
        let pimStatuses = node.osDataStatus()
        XCTAssertEqual(pimStatuses.count, 2)
    }
}
