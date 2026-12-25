import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Segmented selector for `IntroPolicy` (`Off`, `Ask`, `Auto`).
public struct IntroPolicyPicker: View {
    @Binding public var policy: IntroPolicy

    public init(policy: Binding<IntroPolicy>) {
        self._policy = policy
    }

    public var body: some View {
        Picker("Allow Introductions", selection: $policy) {
            Text("Off").tag(IntroPolicy.off)
            Text("Ask").tag(IntroPolicy.ask)
            Text("Auto").tag(IntroPolicy.auto)
        }
        .pickerStyle(.segmented)
    }
}

/// In-person QR Introduction sheet: choose persona → show QR or scan/paste peer QR → confirm SAS emoji → open DM!
public struct QrIntroSheet: View {
    @Bindable var runtime: SubverseRuntime
    @Environment(\.dismiss) private var dismiss

    @State private var modeTab: Int = 0 // 0 = Show My QR, 1 = Scan / Paste Peer QR
    @State private var selectedIdentityKind: Int = 0 // 0 = active, 1 = fresh anon
    @State private var pastedPayload: String = ""
    @State private var localName: String = ""
    @State private var introPolicy: IntroPolicy = .ask
    @State private var errorMsg: String?

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 18) {
                    switch runtime.qrIntroStage {
                    case .idle:
                        startView
                    case .waitingForScan(_, let qrPayload, _):
                        waitingView(qrPayload: qrPayload)
                    case .connecting:
                        VStack(spacing: 12) {
                            ProgressView()
                            Text("Connecting to peer over mesh…")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 32)
                    case .confirming(let sessionId, let peerAddress, let peerDisplayName, let peerAvatarBytes, let sasEmoji, let sasCode):
                        confirmingView(
                            sessionId: sessionId,
                            peerAddress: peerAddress,
                            peerDisplayName: peerDisplayName,
                            peerAvatarBytes: peerAvatarBytes,
                            sasEmoji: sasEmoji,
                            sasCode: sasCode
                        )
                    case .completed(_, let weaveId):
                        VStack(spacing: 14) {
                            Image(systemName: "checkmark.circle.fill")
                                .font(.system(size: 48))
                                .foregroundStyle(.green)
                            Text("Connected!")
                                .font(.title3.bold())
                            Button("Open Conversation") {
                                if !weaveId.isEmpty {
                                    runtime.selectWeave(weaveId)
                                }
                                runtime.cancelQrIntro()
                                dismiss()
                            }
                            .buttonStyle(.borderedProminent)
                        }
                        .padding(.vertical, 24)
                    case .failed(let message):
                        VStack(spacing: 12) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.largeTitle)
                                .foregroundStyle(.orange)
                            Text(message)
                                .font(.callout)
                                .multilineTextAlignment(.center)
                            Button("Try Again") {
                                runtime.cancelQrIntro()
                            }
                            .buttonStyle(.borderedProminent)
                        }
                        .padding(.vertical, 20)
                    }

                    if let errorMsg {
                        Text(errorMsg)
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                }
                .padding(20)
            }
            .navigationTitle("Introduce In Person")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") {
                        runtime.cancelQrIntro()
                        dismiss()
                    }
                }
            }
        }
        .frame(minWidth: 380, minHeight: 480)
        .onAppear { runtime.refreshQrIntroStage() }
    }

    private var startView: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Choose which persona to share for this introduction:")
                .font(.subheadline)
                .foregroundStyle(.secondary)

            Picker("Identity", selection: $selectedIdentityKind) {
                Text(runtime.activePersona?.displayName ?? "Current Persona").tag(0)
                Text("Fresh Anonymous").tag(1)
            }
            .pickerStyle(.segmented)

            Button {
                errorMsg = nil
                let choice: IntroIdentityChoice
                if selectedIdentityKind == 1 {
                    choice = .freshAnonymous
                } else if let addr = runtime.activePersona?.rootAddress, !addr.isEmpty {
                    choice = .existing(rootAddress: addr)
                } else {
                    choice = .freshAnonymous
                }
                Task { await runtime.startQrIntro(choice: choice) }
            } label: {
                Label("Show My QR Code", systemImage: "qrcode")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)

            Divider()

            scanOrPasteSection
        }
    }

    private func waitingView(qrPayload: String) -> some View {
        VStack(spacing: 16) {
            Picker("Mode", selection: $modeTab) {
                Text("Show My QR").tag(0)
                Text("Scan / Paste Peer").tag(1)
            }
            .pickerStyle(.segmented)

            if modeTab == 0 {
                QrCodeImageView(payload: qrPayload, size: 220)
                Text("Have the other person scan this QR code—or copy and paste the payload between simulators/desktops.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                Button {
                    PlatformClipboard.copy(qrPayload)
                    runtime.showToast("Copied QR invite payload")
                } label: {
                    Label("Copy QR Payload", systemImage: "doc.on.doc")
                }
                .buttonStyle(.bordered)
            } else {
                scanOrPasteSection
            }
        }
    }

    private var scanOrPasteSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Scan or Paste Peer's QR Payload")
                .font(.headline)

            #if os(iOS)
            CameraQrScannerView { scanned in
                pastedPayload = scanned
                submitScanned(scanned)
            }
            #endif

            TextField("Paste subverse-intro:// payload", text: $pastedPayload, axis: .vertical)
                .font(.caption.monospaced())
                .textFieldStyle(.roundedBorder)
                .lineLimit(2...5)

            Button {
                submitScanned(pastedPayload)
            } label: {
                Label("Connect with Payload", systemImage: "arrow.right.circle.fill")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .disabled(pastedPayload.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }

    private func confirmingView(
        sessionId: String,
        peerAddress: String,
        peerDisplayName: String,
        peerAvatarBytes: Data?,
        sasEmoji: String,
        sasCode: String
    ) -> some View {
        VStack(spacing: 16) {
            if let bytes = peerAvatarBytes, let img = AvatarImageHelper.swiftUIImage(from: bytes) {
                img.resizable().scaledToFill().frame(width: 64, height: 64).clipShape(Circle())
            } else if !peerAddress.isEmpty {
                VisualHashAvatar(rootId: peerAddress, size: 64)
            }

            Text(peerDisplayName.isEmpty ? "New Contact" : peerDisplayName)
                .font(.title3.bold())

            VStack(spacing: 6) {
                Text("Verify Both Devices Show the Same Code")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text(sasEmoji)
                    .font(.system(size: 34))
                Text(sasCode)
                    .font(.title3.monospaced().bold())
            }
            .frame(maxWidth: .infinity)
            .padding(14)
            .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 12))

            TextField("Local Contact Name", text: $localName)
                .textFieldStyle(.roundedBorder)
                .onAppear {
                    if localName.isEmpty { localName = peerDisplayName }
                }

            VStack(alignment: .leading, spacing: 6) {
                Text("Allow \(peerDisplayName.isEmpty ? "contact" : peerDisplayName) to introduce others?")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                IntroPolicyPicker(policy: $introPolicy)
            }

            Button {
                errorMsg = nil
                let chosenName = localName.trimmingCharacters(in: .whitespacesAndNewlines)
                Task {
                    let out = await runtime.confirmQrIntro(
                        sessionId: sessionId,
                        localName: chosenName.isEmpty ? peerDisplayName : chosenName,
                        introPolicy: introPolicy
                    )
                    if let out, !out.ok {
                        errorMsg = out.errorMessage ?? "Could not confirm introduction"
                    }
                }
            } label: {
                if runtime.isBusy {
                    ProgressView().frame(maxWidth: .infinity)
                } else {
                    Text("Codes Match — Connect")
                        .frame(maxWidth: .infinity)
                }
            }
            .buttonStyle(.borderedProminent)
            .disabled(runtime.isBusy)
        }
    }

    private func submitScanned(_ payload: String) {
        errorMsg = nil
        Task {
            let out = await runtime.submitScannedQr(payload)
            if let out, !out.ok {
                errorMsg = out.errorMessage ?? "Invalid QR payload"
            }
        }
    }
}

/// Multi-Device Pairing sheet ("Link New Device" / "Pair Existing Device") with QR display,
/// camera/paste scan, and live SAS emoji verification.
public struct LinkNewDeviceSheet: View {
    @Bindable var runtime: SubverseRuntime
    let startAsNewDevice: Bool
    @Environment(\.dismiss) private var dismiss

    @State private var pastedPayload: String = ""
    @State private var errorMsg: String?

    public init(runtime: SubverseRuntime, startAsNewDevice: Bool = false) {
        self.runtime = runtime
        self.startAsNewDevice = startAsNewDevice
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 18) {
                    switch runtime.devicePairStage {
                    case .idle:
                        idleView
                    case .waitingForExistingDevice(_, let qrPayload, _):
                        VStack(spacing: 14) {
                            QrCodeImageView(payload: qrPayload, size: 220)
                            Text("Scan this QR code from your already-signed-in Subverse device—or copy and paste the payload.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .multilineTextAlignment(.center)
                            Button {
                                PlatformClipboard.copy(qrPayload)
                                runtime.showToast("Copied device pairing payload")
                            } label: {
                                Label("Copy Pairing Payload", systemImage: "doc.on.doc")
                            }
                            .buttonStyle(.bordered)
                        }
                    case .confirming(let sessionId, let peerDeviceName, let sasEmoji, let sasCode, let isAuthorizer):
                        VStack(spacing: 14) {
                            Image(systemName: "laptopcomputer.and.iphone")
                                .font(.system(size: 40))
                                .foregroundStyle(.tint)
                            Text(isAuthorizer ? "Authorize \"\(peerDeviceName)\"?" : "Pair with \"\(peerDeviceName)\"?")
                                .font(.title3.bold())
                            VStack(spacing: 6) {
                                Text("Confirm Both Devices Match")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                Text(sasEmoji)
                                    .font(.system(size: 34))
                                Text(sasCode)
                                    .font(.title3.monospaced().bold())
                            }
                            .frame(maxWidth: .infinity)
                            .padding(14)
                            .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 12))

                            Button {
                                errorMsg = nil
                                Task {
                                    let out = await runtime.confirmDevicePairing(sessionId: sessionId)
                                    if let out, !out.ok {
                                        errorMsg = out.errorMessage ?? "Pairing confirmation failed"
                                    }
                                }
                            } label: {
                                if runtime.isBusy {
                                    ProgressView().frame(maxWidth: .infinity)
                                } else {
                                    Text("Codes Match — Confirm Pairing")
                                        .frame(maxWidth: .infinity)
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(runtime.isBusy)
                        }
                    case .completed(_, let hopDepth):
                        VStack(spacing: 12) {
                            Image(systemName: "checkmark.seal.fill")
                                .font(.system(size: 48))
                                .foregroundStyle(.green)
                            Text("Device Paired (Hop \(hopDepth))")
                                .font(.title3.bold())
                            Text("Your encrypted vault, contacts, and personas will sync automatically.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                                .multilineTextAlignment(.center)
                            Button("Done") {
                                runtime.cancelDevicePairing()
                                dismiss()
                            }
                            .buttonStyle(.borderedProminent)
                        }
                    case .failed(let message):
                        VStack(spacing: 12) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.largeTitle)
                                .foregroundStyle(.orange)
                            Text(message)
                                .font(.callout)
                                .multilineTextAlignment(.center)
                            Button("Reset") {
                                runtime.cancelDevicePairing()
                            }
                            .buttonStyle(.borderedProminent)
                        }
                    }

                    if let errorMsg {
                        Text(errorMsg)
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                }
                .padding(20)
            }
            .navigationTitle(startAsNewDevice ? "Pair This Device" : "Link New Device")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") {
                        runtime.cancelDevicePairing()
                        dismiss()
                    }
                }
            }
        }
        .frame(minWidth: 380, minHeight: 460)
        .onAppear {
            runtime.refreshDevicePairStage()
            if startAsNewDevice, case .idle = runtime.devicePairStage {
                Task { await runtime.startPairNewDevice() }
            }
        }
    }

    private var idleView: some View {
        VStack(alignment: .leading, spacing: 16) {
            if startAsNewDevice {
                Button {
                    Task { await runtime.startPairNewDevice() }
                } label: {
                    Label("Generate Pairing QR for This Device", systemImage: "qrcode")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
            } else {
                Text("Scan or paste the pairing QR shown on your new Subverse device:")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)

                #if os(iOS)
                CameraQrScannerView { scanned in
                    pastedPayload = scanned
                    submitPairPayload(scanned)
                }
                #endif

                TextField("Paste subverse-pair:// payload", text: $pastedPayload, axis: .vertical)
                    .font(.caption.monospaced())
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(2...5)

                Button {
                    submitPairPayload(pastedPayload)
                } label: {
                    Label("Authorize Device Payload", systemImage: "checkmark.shield")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .disabled(pastedPayload.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private func submitPairPayload(_ payload: String) {
        errorMsg = nil
        Task {
            let out = await runtime.submitScannedPairQr(payload)
            if let out, !out.ok {
                errorMsg = out.errorMessage ?? "Invalid pairing payload"
            }
        }
    }
}

/// Sheet for brokering an online introduction between two trusted contacts.
public struct IntroduceContactsSheet: View {
    @Bindable var runtime: SubverseRuntime
    @Environment(\.dismiss) private var dismiss

    @State private var partyA: String = ""
    @State private var partyB: String = ""
    @State private var note: String = ""
    @State private var errorMsg: String?

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    public var body: some View {
        NavigationStack {
            Form {
                if runtime.trustedContacts.count < 2 {
                    Text("You need at least two trusted contacts to broker an introduction.")
                        .foregroundStyle(.secondary)
                } else {
                    Section("Select Two Contacts") {
                        Picker("First Contact", selection: $partyA) {
                            Text("Choose…").tag("")
                            ForEach(runtime.trustedContacts, id: \.address) { c in
                                Text(c.localName.isEmpty ? c.displayName : c.localName).tag(c.address)
                            }
                        }
                        Picker("Second Contact", selection: $partyB) {
                            Text("Choose…").tag("")
                            ForEach(runtime.trustedContacts.filter { $0.address != partyA }, id: \.address) { c in
                                Text(c.localName.isEmpty ? c.displayName : c.localName).tag(c.address)
                            }
                        }
                    }

                    Section("Optional Note") {
                        TextField("Say how they know you…", text: $note, axis: .vertical)
                            .lineLimit(2...4)
                    }
                }

                if let errorMsg {
                    Section {
                        Text(errorMsg).foregroundStyle(.red).font(.footnote)
                    }
                }
            }
            .navigationTitle("Introduce Contacts")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Send Intro") {
                        errorMsg = nil
                        let cleanNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
                        Task {
                            let out = await runtime.introduceContacts(
                                partyAAddress: partyA,
                                partyBAddress: partyB,
                                note: cleanNote.isEmpty ? nil : cleanNote
                            )
                            if let out, out.ok {
                                dismiss()
                            } else {
                                errorMsg = out?.errorMessage ?? "Could not send introduction"
                            }
                        }
                    }
                    .disabled(partyA.isEmpty || partyB.isEmpty || partyA == partyB || runtime.isBusy)
                }
            }
        }
        .frame(minWidth: 360, minHeight: 360)
        .onAppear { runtime.refreshPersonas() }
    }
}

/// Confirmation sheet for accepting an incoming brokered introduction (`IntroInvite`).
public struct AcceptIntroSheet: View {
    @Bindable var runtime: SubverseRuntime
    public let inviteId: String
    public let suggestedName: String
    @Environment(\.dismiss) private var dismiss

    @State private var localName: String = ""
    @State private var introPolicy: IntroPolicy = .ask
    @State private var errorMsg: String?

    public init(runtime: SubverseRuntime, inviteId: String, suggestedName: String) {
        self.runtime = runtime
        self.inviteId = inviteId
        self.suggestedName = suggestedName
    }

    public var body: some View {
        NavigationStack {
            Form {
                Section("Contact Details") {
                    TextField("Local Name", text: $localName)
                }
                Section("Introduction Policy") {
                    IntroPolicyPicker(policy: $introPolicy)
                }
                if let errorMsg {
                    Section { Text(errorMsg).foregroundStyle(.red).font(.footnote) }
                }
            }
            .navigationTitle("Accept Introduction")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Accept") {
                        errorMsg = nil
                        let clean = localName.trimmingCharacters(in: .whitespacesAndNewlines)
                        Task {
                            let out = await runtime.acceptIntroduction(
                                inviteId: inviteId,
                                localName: clean.isEmpty ? suggestedName : clean,
                                introPolicy: introPolicy
                            )
                            if let out, out.ok {
                                dismiss()
                            } else {
                                errorMsg = out?.errorMessage ?? "Failed accepting introduction"
                            }
                        }
                    }
                    .disabled(runtime.isBusy)
                }
            }
        }
        .frame(minWidth: 340, minHeight: 280)
        .onAppear {
            if localName.isEmpty { localName = suggestedName }
        }
    }
}
