import AVFoundation
import Foundation
import XCTest
@testable import SubverseCoreFFI
@testable import SubverseKit

final class VoiceAudioTests: XCTestCase {
    @MainActor
    func testFlacVoiceNoteStreamInfoNormalizationAndOffMainThreadPlayback() async throws {
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory.appendingPathComponent("subverse-voice-\(UUID().uuidString)", isDirectory: true)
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
            deviceName: "Voice Audio Test",
            host: host
        )
        host.attach(node: node)

        // 16,000 samples (1.0s) is not a multiple of 4,096 (last block = 3,712 samples),
        // exercising fixed-blocksize STREAMINFO normalization for CoreAudio AVAudioPlayer.
        let sampleCount = 16_000
        let sineSamples: [Int16] = (0..<sampleCount).map { i in
            let phase = 2.0 * Double.pi * 440.0 * Double(i) / 16_000.0
            return Int16((sin(phase) * 10_000.0).rounded())
        }
        let outcome = node.ingestVoiceNotePcm(title: "Sim Voice Note", sampleRate: 16_000, samplesI16: sineSamples)
        XCTAssertTrue(outcome.ok, "ingestVoiceNotePcm failed: \(outcome.errorMessage ?? "none")")

        let tree = try XCTUnwrap(node.inspectSlot(index: 0))
        let root = try XCTUnwrap(tree.nodes.first(where: { $0.id == tree.root }))
        let handle = try XCTUnwrap(root.itemHandle)
        let rawFlac = try XCTUnwrap(node.readAudioBytes(itemHandle: handle))

        let normalizedFlac = VoicePlayer.normalizeFlacStreamInfo(rawFlac)
        XCTAssertEqual(normalizedFlac.count, rawFlac.count)
        // STREAMINFO min_block_size (bytes 8..9) must match max_block_size (bytes 10..11) for fixed-blocking frames.
        XCTAssertEqual(normalizedFlac[8], normalizedFlac[10])
        XCTAssertEqual(normalizedFlac[9], normalizedFlac[11])

        let directPlayer = try AVAudioPlayer(data: normalizedFlac, fileTypeHint: VoicePlayer.flacFileTypeHint)
        directPlayer.enableRate = true
        XCTAssertTrue(directPlayer.prepareToPlay(), "CoreAudio AVAudioPlayer must prepare normalized Rust FLAC cleanly")
        XCTAssertEqual(directPlayer.duration, 1.0, accuracy: 0.05)

        // Verify @MainActor VoicePlayer optimistic state transitions, speed cycling, seeking, pause, and stop.
        let voicePlayer = VoicePlayer()
        XCTAssertThrowsError(try voicePlayer.togglePlay(audioId: "missing", durationMs: 1_000) { nil })

        try voicePlayer.togglePlay(audioId: "vn-1", durationMs: 1_000) { rawFlac }
        XCTAssertEqual(voicePlayer.activePlayback?.audioId, "vn-1")
        XCTAssertEqual(voicePlayer.activePlayback?.isPlaying, true)

        voicePlayer.seek(audioId: "vn-1", durationMs: 1_000, fraction: 0.5) { nil }
        XCTAssertEqual(voicePlayer.activePlayback?.progress ?? 0.0, 0.5, accuracy: 0.05)

        voicePlayer.cycleSpeed()
        XCTAssertEqual(voicePlayer.stickySpeed, 1.5, accuracy: 0.01)
        XCTAssertEqual(voicePlayer.activePlayback?.speed ?? 0.0, 1.5, accuracy: 0.01)

        // Pause via second togglePlay
        try voicePlayer.togglePlay(audioId: "vn-1", durationMs: 1_000) { nil }
        XCTAssertEqual(voicePlayer.activePlayback?.isPlaying, false)

        voicePlayer.stop()
        XCTAssertNil(voicePlayer.activePlayback)
    }
}
