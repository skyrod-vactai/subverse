import CoreGraphics
import Foundation
import ImageIO
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
@preconcurrency import SubverseCoreFFI

/// Cross-platform (iOS + macOS) raster image decoder/downscaler emitting JPEG `AvatarUpload`
/// (also handles HEIC/HEIF photos from iPhone so Linux Desktop & Android peers can decode them).
public enum AvatarImageHelper {
    public static func makeAvatarUpload(from rawData: Data, filename: String = "avatar.jpg", maxEdge: Int = 512) -> AvatarUpload? {
        guard let src = CGImageSourceCreateWithData(rawData as CFData, nil) else {
            return nil
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxEdge,
        ]
        guard let cgImage = CGImageSourceCreateThumbnailAtIndex(src, 0, options as CFDictionary)
            ?? CGImageSourceCreateImageAtIndex(src, 0, nil)
        else {
            return nil
        }

        let mutableData = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(
            mutableData,
            UTType.jpeg.identifier as CFString,
            1,
            nil
        ) else {
            return nil
        }
        let encodeProps: [CFString: Any] = [kCGImageDestinationLossyCompressionQuality: 0.85]
        CGImageDestinationAddImage(dest, cgImage, encodeProps as CFDictionary)
        guard CGImageDestinationFinalize(dest) else {
            return nil
        }

        let base = (filename as NSString).deletingPathExtension
        let outName = base.isEmpty ? "avatar.jpg" : "\(base).jpg"
        return AvatarUpload(
            fileName: outName,
            mimeType: "image/jpeg",
            width: UInt32(cgImage.width),
            height: UInt32(cgImage.height),
            bytes: mutableData as Data
        )
    }

    public static func swiftUIImage(from data: Data) -> Image? {
        guard let src = CGImageSourceCreateWithData(data as CFData, nil),
              let cgImage = CGImageSourceCreateImageAtIndex(src, 0, nil)
        else {
            return nil
        }
        return Image(decorative: cgImage, scale: 1.0)
    }
}

private enum WelcomeChoice {
    case menu
    case createNew
    case restore
    case pairExisting
}

/// Full onboarding flow matching Desktop (`onboarding.rs`) and Android (`GettingStartedScreen`):
/// Welcome → Entropy Pad / Mnemonic Restore / Pair Device → 12-Word Backup & Quiz → Profile Setup.
public struct OnboardingFlowView: View {
    @Bindable var runtime: SubverseRuntime

    @State private var choice: WelcomeChoice = .menu
    @State private var entropyTrail: [CGPoint] = []
    @State private var lastEntropySentAt: Date = .distantPast

    // Restore state
    @State private var restorePhrase: String = ""
    @State private var restorePassphrase: String = ""
    @State private var restoreError: String?

    // Backup quiz state
    @State private var backupQuizStep: Bool = false
    @State private var quizWordA: String = ""
    @State private var quizWordB: String = ""
    @State private var backupQuizError: String?
    @State private var showRiskEscape: Bool = false

    // Profile setup state
    @State private var displayName: String = ""
    @State private var bio: String = ""
    @State private var fields: [ProfileFieldItem] = [
        ProfileFieldItem(kind: .email, label: "Email", value: "", publishPublic: false),
        ProfileFieldItem(kind: .phone, label: "Phone", value: "", publishPublic: false),
        ProfileFieldItem(kind: .organization, label: "Organization", value: "", publishPublic: false),
        ProfileFieldItem(kind: .address, label: "Address", value: "", publishPublic: false),
    ]
    @State private var privateShipping: String = ""
    @State private var saveShippingPrivately: Bool = true
    @State private var avatarUpload: AvatarUpload?
    @State private var selectedPhotoItem: PhotosPickerItem?
    @State private var showVcardImporter: Bool = false
    @State private var profileError: String?

    // Pair existing device (paste QR payload in M1; camera QR arrives in M5)
    @State private var pairPayloadInput: String = ""
    @State private var pairStatusMessage: String?

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 24) {
                    if let status = runtime.onboardingStatus {
                        switch status.stage {
                        case .unprovisioned:
                            unprovisionedView(status: status)
                        case .awaitingBackup(let words, let quizA, let quizB):
                            backupView(words: words, quizIndexA: quizA, quizIndexB: quizB)
                        case .awaitingProfile(let rootAddress):
                            profileSetupView(rootAddress: rootAddress)
                        case .ready:
                            ProgressView("Opening Subverse…")
                        }
                    } else {
                        ProgressView("Initializing Subverse…")
                    }
                }
                .frame(maxWidth: 560)
                .padding(24)
                .frame(maxWidth: .infinity)
            }
            .navigationTitle("Welcome to Subverse")
            .fileImporter(
                isPresented: $showVcardImporter,
                allowedContentTypes: [UTType.vCard, .plainText],
                allowsMultipleSelection: false
            ) { result in
                handleVcardImport(result)
            }
            .onChange(of: selectedPhotoItem) { _, newItem in
                guard let newItem else { return }
                Task {
                    if let data = try? await newItem.loadTransferable(type: Data.self),
                       let upload = AvatarImageHelper.makeAvatarUpload(from: data) {
                        avatarUpload = upload
                    }
                }
            }
        }
    }

    // MARK: - Stage 1: Unprovisioned

    @ViewBuilder
    private func unprovisionedView(status: OnboardingStatus) -> some View {
        switch choice {
        case .menu:
            VStack(spacing: 16) {
                Image(systemName: "network")
                    .font(.system(size: 52))
                    .foregroundStyle(.tint)
                    .padding(.top, 12)
                Text("Own Your Identity & Data")
                    .font(.title2.bold())
                Text("Subverse derives your cryptographic identities locally from a 12-word recovery phrase—no central accounts, no servers holding your keys.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)

                VStack(spacing: 12) {
                    Button {
                        choice = .createNew
                    } label: {
                        Label("Create New Identity", systemImage: "sparkles")
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                    }
                    .buttonStyle(.borderedProminent)

                    Button {
                        choice = .restore
                    } label: {
                        Label("Restore from 12-Word Backup", systemImage: "key.fill")
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                    }
                    .buttonStyle(.bordered)

                    Button {
                        choice = .pairExisting
                    } label: {
                        Label("Pair with Existing Device", systemImage: "qrcode")
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                    }
                    .buttonStyle(.bordered)
                }
                .padding(.top, 8)
            }

        case .createNew:
            entropyCollectionView(status: status)

        case .restore:
            restoreMnemonicView()

        case .pairExisting:
            pairExistingDeviceView()
        }
    }

    private func entropyCollectionView(status: OnboardingStatus) -> some View {
        let progress = status.entropyTarget > 0
            ? min(Double(status.entropyEvents) / Double(status.entropyTarget), 1.0)
            : 0.0

        return VStack(alignment: .leading, spacing: 16) {
            HStack {
                Button("← Back") { choice = .menu }
                Spacer()
                Text("Step 1 of 3 · Entropy")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
            }

            Text("Stir in Local Randomness")
                .font(.title3.bold())
            Text("Drag your finger or cursor unpredictably inside the box below. Your motion timing is mixed with Apple's hardware CSPRNG to generate your 12-word master phrase.")
                .font(.subheadline)
                .foregroundStyle(.secondary)

            ZStack {
                RoundedRectangle(cornerRadius: 16)
                    .fill(.quaternary.opacity(0.45))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16)
                            .strokeBorder(status.entropyReady ? Color.green : Color.accentColor.opacity(0.6), lineWidth: 2)
                    )

                Canvas { ctx, _ in
                    guard entropyTrail.count > 1 else { return }
                    var path = Path()
                    path.move(to: entropyTrail[0])
                    for pt in entropyTrail.dropFirst() {
                        path.addLine(to: pt)
                    }
                    ctx.stroke(path, with: .color(.accentColor.opacity(0.7)), lineWidth: 2.5)
                }

                VStack(spacing: 6) {
                    Image(systemName: status.entropyReady ? "checkmark.seal.fill" : "hand.draw")
                        .font(.title)
                        .foregroundStyle(status.entropyReady ? .green : .secondary)
                    Text(status.entropyReady ? "Entropy collected!" : "Draw randomly here")
                        .font(.callout.weight(.medium))
                        .foregroundStyle(.secondary)
                }
                .allowsHitTesting(false)
            }
            .frame(height: 220)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        let loc = value.location
                        entropyTrail.append(loc)
                        if entropyTrail.count > 90 {
                            entropyTrail.removeFirst(entropyTrail.count - 90)
                        }
                        let now = Date()
                        if now.timeIntervalSince(lastEntropySentAt) >= 0.025 {
                            lastEntropySentAt = now
                            var bytes = Data()
                            var x = loc.x.bitPattern
                            var y = loc.y.bitPattern
                            bytes.append(Data(bytes: &x, count: MemoryLayout<UInt64>.size))
                            bytes.append(Data(bytes: &y, count: MemoryLayout<UInt64>.size))
                            runtime.recordEntropy(bytes: bytes)
                        }
                    }
            )

            VStack(alignment: .leading, spacing: 4) {
                ProgressView(value: progress)
                    .tint(status.entropyReady ? .green : .accentColor)
                Text("\(status.entropyEvents) / \(status.entropyTarget) entropy samples")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }

            Button {
                Task {
                    _ = await runtime.generateOnboardingSeed()
                }
            } label: {
                if runtime.isBusy {
                    ProgressView()
                        .frame(maxWidth: .infinity)
                } else {
                    Text("Generate 12-Word Recovery Phrase")
                        .frame(maxWidth: .infinity)
                }
            }
            .buttonStyle(.borderedProminent)
            .disabled(!status.entropyReady || runtime.isBusy)
        }
    }

    private func restoreMnemonicView() -> some View {
        let currentToken = restorePhrase
            .split(separator: " ", omittingEmptySubsequences: false)
            .last
            .map(String.init) ?? ""
        let suggestions = currentToken.isEmpty ? [] : runtime.suggestMnemonicWords(prefix: currentToken, limit: 6)

        return VStack(alignment: .leading, spacing: 16) {
            Button("← Back") { choice = .menu }

            Text("Restore from 12-Word Backup")
                .font(.title3.bold())
            Text("Enter your 12 BIP-39 recovery words separated by spaces. Your encrypted vault and personas will hydrate automatically once connected to a peer or relay.")
                .font(.subheadline)
                .foregroundStyle(.secondary)

            TextEditor(text: $restorePhrase)
                .font(.body.monospaced())
                .frame(minHeight: 96)
                .padding(8)
                .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 10))
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
                .autocorrectionDisabled()

            if !suggestions.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(suggestions, id: \.self) { word in
                            Button(word) {
                                applyMnemonicSuggestion(word)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }
                }
            }

            SecureField("Optional BIP-39 Passphrase", text: $restorePassphrase)
                .textFieldStyle(.roundedBorder)

            if let restoreError {
                Text(restoreError)
                    .font(.footnote)
                    .foregroundStyle(.red)
            }

            Button {
                restoreError = nil
                Task {
                    let outcome = await runtime.restoreFromMnemonic(
                        phrase: restorePhrase.trimmingCharacters(in: .whitespacesAndNewlines),
                        passphrase: restorePassphrase
                    )
                    if let outcome, !outcome.ok {
                        restoreError = outcome.errorMessage ?? "Invalid recovery phrase"
                    }
                }
            } label: {
                if runtime.isBusy {
                    ProgressView().frame(maxWidth: .infinity)
                } else {
                    Text("Restore Identity").frame(maxWidth: .infinity)
                }
            }
            .buttonStyle(.borderedProminent)
            .disabled(restorePhrase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || runtime.isBusy)
        }
    }

    private func applyMnemonicSuggestion(_ word: String) {
        var parts = restorePhrase.split(separator: " ", omittingEmptySubsequences: false).map(String.init)
        if parts.isEmpty {
            restorePhrase = word + " "
        } else {
            parts[parts.count - 1] = word
            restorePhrase = parts.joined(separator: " ") + " "
        }
    }

    private func pairExistingDeviceView() -> some View {
        VStack(alignment: .leading, spacing: 16) {
            Button("← Back") {
                runtime.cancelDevicePairing()
                choice = .menu
            }

            Text("Pair with Existing Device")
                .font(.title3.bold())

            switch runtime.devicePairStage {
            case .idle:
                Text("Generate a pairing QR code on this new device, then scan or paste it on your existing Subverse device (Identity → Link New Device).")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                Button {
                    Task { await runtime.startPairNewDevice() }
                } label: {
                    Label("Generate Pairing QR Code", systemImage: "qrcode")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)

            case .waitingForExistingDevice(_, let qrPayload, _):
                VStack(spacing: 14) {
                    QrCodeImageView(payload: qrPayload, size: 220)
                    Text("Scan this QR on your existing Subverse device—or copy and paste the payload below.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                    Button {
                        PlatformClipboard.copy(qrPayload)
                        runtime.showToast("Copied pairing payload")
                    } label: {
                        Label("Copy Pairing Payload", systemImage: "doc.on.doc")
                    }
                    .buttonStyle(.bordered)
                }
                .frame(maxWidth: .infinity)

            case .confirming(let sessionId, let peerDeviceName, let sasEmoji, let sasCode, _):
                VStack(spacing: 14) {
                    Text("Confirm Pairing with \"\(peerDeviceName)\"")
                        .font(.headline)
                    VStack(spacing: 6) {
                        Text("Verify Both Devices Match")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Text(sasEmoji).font(.system(size: 34))
                        Text(sasCode).font(.title3.monospaced().bold())
                    }
                    .frame(maxWidth: .infinity)
                    .padding(14)
                    .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 12))

                    Button {
                        pairStatusMessage = nil
                        Task {
                            let out = await runtime.confirmDevicePairing(sessionId: sessionId)
                            if let out, !out.ok {
                                pairStatusMessage = out.errorMessage ?? "Pairing failed"
                            }
                        }
                    } label: {
                        if runtime.isBusy {
                            ProgressView().frame(maxWidth: .infinity)
                        } else {
                            Text("Codes Match — Complete Pairing")
                                .frame(maxWidth: .infinity)
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(runtime.isBusy)
                }

            case .completed:
                VStack(spacing: 12) {
                    Image(systemName: "checkmark.seal.fill")
                        .font(.largeTitle)
                        .foregroundStyle(.green)
                    Text("Paired! Hydrating your vault…")
                        .font(.headline)
                }
                .frame(maxWidth: .infinity)

            case .failed(let message):
                Text(message).foregroundStyle(.red).font(.footnote)
                Button("Try Again") {
                    runtime.cancelDevicePairing()
                    Task { await runtime.startPairNewDevice() }
                }
                .buttonStyle(.bordered)
            }

            if let pairStatusMessage {
                Text(pairStatusMessage)
                    .font(.footnote)
                    .foregroundStyle(.red)
            }
        }
    }

    // MARK: - Stage 2: 12-Word Paper Backup & Quiz

    @ViewBuilder
    private func backupView(words: [String], quizIndexA: UInt32, quizIndexB: UInt32) -> some View {
        if !backupQuizStep {
            VStack(alignment: .leading, spacing: 16) {
                Text("Step 2 of 3 · Write Down Your 12 Words")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)

                Text("Paper Recovery Phrase")
                    .font(.title3.bold())
                Text("Write these 12 words down on paper in order. On the next screen they will be hidden to verify your backup, and the master root key will be permanently wiped from this device.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)

                LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible()), GridItem(.flexible())], spacing: 10) {
                    ForEach(Array(words.enumerated()), id: \.offset) { idx, word in
                        HStack(spacing: 6) {
                            Text("\(idx + 1).")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                                .frame(width: 22, alignment: .trailing)
                            Text(word)
                                .font(.body.monospaced().weight(.medium))
                                .textSelection(.enabled)
                            Spacer(minLength: 0)
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 8)
                        .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 8))
                    }
                }

                Button {
                    backupQuizStep = true
                    backupQuizError = nil
                    showRiskEscape = false
                } label: {
                    Text("I've Written Them Down → Verify")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
            }
        } else {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Button("← Back to Words") {
                        backupQuizStep = false
                        backupQuizError = nil
                    }
                    Spacer()
                    Text("Step 2 of 3 · Verify Backup")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                }

                Text("Confirm Your Paper Backup")
                    .font(.title3.bold())
                Text("Your 12 words are hidden. Enter these two words from your written backup:")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)

                VStack(alignment: .leading, spacing: 12) {
                    TextField("Word #\(quizIndexA + 1)", text: $quizWordA)
                        .textFieldStyle(.roundedBorder)
                        .font(.body.monospaced())
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled()

                    TextField("Word #\(quizIndexB + 1)", text: $quizWordB)
                        .textFieldStyle(.roundedBorder)
                        .font(.body.monospaced())
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled()
                }

                if let backupQuizError {
                    Text(backupQuizError)
                        .font(.footnote)
                        .foregroundStyle(.red)
                }

                Button {
                    backupQuizError = nil
                    Task {
                        let outcome = await runtime.confirmSeedBackup(
                            wordA: quizWordA.trimmingCharacters(in: .whitespacesAndNewlines),
                            wordB: quizWordB.trimmingCharacters(in: .whitespacesAndNewlines)
                        )
                        if let outcome, !outcome.ok {
                            backupQuizError = outcome.errorMessage ?? "Words did not match your backup."
                            showRiskEscape = true
                        }
                    }
                } label: {
                    if runtime.isBusy {
                        ProgressView().frame(maxWidth: .infinity)
                    } else {
                        Text("Verify Backup & Wipe Root Key →")
                            .frame(maxWidth: .infinity)
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(quizWordA.isEmpty || quizWordB.isEmpty || runtime.isBusy)

                if !showRiskEscape {
                    Button("I can't write them down right now…") {
                        showRiskEscape = true
                    }
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                } else {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Without a paper backup, losing this device means permanently losing recovery access to your root identity.")
                            .font(.caption)
                            .foregroundStyle(.orange)
                        Button("Continue Without Backup (Accept Risk)", role: .destructive) {
                            Task {
                                _ = await runtime.skipSeedBackupAcceptingRisk()
                            }
                        }
                        .buttonStyle(.bordered)
                    }
                    .padding(12)
                    .background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
                }
            }
        }
    }

    // MARK: - Stage 3: Profile Setup

    private func profileSetupView(rootAddress: String) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Step 3 of 3 · Public Profile")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)

            HStack(spacing: 14) {
                if let upload = avatarUpload, let img = AvatarImageHelper.swiftUIImage(from: upload.bytes) {
                    img
                        .resizable()
                        .scaledToFill()
                        .frame(width: 64, height: 64)
                        .clipShape(Circle())
                } else {
                    VisualHashAvatar(rootId: rootAddress, size: 64)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Set Up Your Identity")
                        .font(.title3.bold())
                    Text(rootAddress)
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                    HStack(spacing: 10) {
                        PhotosPicker(selection: $selectedPhotoItem, matching: .images) {
                            Label("Photo", systemImage: "photo")
                        }
                        .controlSize(.small)
                        .buttonStyle(.bordered)

                        Button {
                            showVcardImporter = true
                        } label: {
                            Label("Import vCard", systemImage: "person.crop.rectangle")
                        }
                        .controlSize(.small)
                        .buttonStyle(.bordered)
                    }
                }
            }

            TextField("Display Name", text: $displayName)
                .textFieldStyle(.roundedBorder)

            TextField("Bio (Public, optional)", text: $bio, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .lineLimit(2...4)

            Divider()

            Text("Optional Contact Fields (only checked items are published)")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(.secondary)

            ForEach($fields, id: \.kind) { $field in
                HStack(spacing: 10) {
                    TextField(field.label, text: $field.value)
                        .textFieldStyle(.roundedBorder)
                    Toggle("Public", isOn: $field.publishPublic)
                        .labelsHidden()
                        .help("Publish \(field.label) to public profile")
                }
            }

            Divider()

            VStack(alignment: .leading, spacing: 6) {
                Toggle("Save Private Shipping Address (Encrypted Vault Only)", isOn: $saveShippingPrivately)
                    .font(.footnote.weight(.medium))
                if saveShippingPrivately {
                    TextField("Shipping Address (never public)", text: $privateShipping, axis: .vertical)
                        .textFieldStyle(.roundedBorder)
                        .lineLimit(2...3)
                }
            }

            if let profileError {
                Text(profileError)
                    .font(.footnote)
                    .foregroundStyle(.red)
            }

            Button {
                profileError = nil
                Task {
                    let cleanName = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
                    let shipping = saveShippingPrivately && !privateShipping.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        ? privateShipping.trimmingCharacters(in: .whitespacesAndNewlines)
                        : nil
                    let outcome = await runtime.completeProfileSetup(
                        displayName: cleanName.isEmpty ? "Subverse User" : cleanName,
                        bio: bio.trimmingCharacters(in: .whitespacesAndNewlines),
                        checkedFields: fields,
                        avatar: avatarUpload,
                        privateShippingAddress: shipping
                    )
                    if let outcome, !outcome.ok {
                        profileError = outcome.errorMessage ?? "Could not complete profile setup"
                    }
                }
            } label: {
                if runtime.isBusy {
                    ProgressView().frame(maxWidth: .infinity)
                } else {
                    Text("Complete Setup")
                        .frame(maxWidth: .infinity)
                }
            }
            .buttonStyle(.borderedProminent)
            .disabled(runtime.isBusy)
        }
    }

    private func handleVcardImport(_ result: Result<[URL], Error>) {
        guard case .success(let urls) = result, let url = urls.first else { return }
        let accessed = url.startAccessingSecurityScopedResource()
        defer { if accessed { url.stopAccessingSecurityScopedResource() } }
        guard let vcfText = try? String(contentsOf: url, encoding: .utf8),
              let draft = runtime.parseVcardForProfile(vcfText)
        else {
            return
        }
        if !draft.displayName.isEmpty { displayName = draft.displayName }
        if !draft.bio.isEmpty { bio = draft.bio }
        if !draft.fields.isEmpty { fields = draft.fields }
        if !draft.privateShippingAddress.isEmpty {
            privateShipping = draft.privateShippingAddress
            saveShippingPrivately = draft.saveShippingPrivately
        }
    }
}
