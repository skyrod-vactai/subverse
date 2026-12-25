import CoreImage
import CoreImage.CIFilterBuiltins
import SwiftUI

#if os(iOS)
import AVFoundation
import UIKit
#endif

/// Crisp non-interpolated QR code image generated natively via CoreImage (`CIQRCodeGenerator`).
public struct QrCodeImageView: View {
    public let payload: String
    public let size: CGFloat

    public init(payload: String, size: CGFloat = 220) {
        self.payload = payload
        self.size = size
    }

    public var body: some View {
        if let cgImage = Self.makeQrCGImage(from: payload) {
            Image(decorative: cgImage, scale: 1.0)
                .interpolation(.none)
                .resizable()
                .scaledToFit()
                .frame(width: size, height: size)
                .padding(12)
                .background(Color.white, in: RoundedRectangle(cornerRadius: 14))
        } else {
            ContentUnavailableView("Unable to render QR", systemImage: "qrcode")
                .frame(width: size, height: size)
        }
    }

    private static func makeQrCGImage(from payload: String) -> CGImage? {
        let context = CIContext()
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(payload.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 8, y: 8))
        return context.createCGImage(scaled, from: scaled.extent)
    }
}

#if os(iOS)
/// Live AVFoundation QR scanner for physical iOS/iPadOS devices.
/// Automatically reports an explanatory fallback message on Simulator where no camera exists.
public struct CameraQrScannerView: View {
    public let onScanned: (String) -> Void
    @State private var unavailableReason: String?

    public init(onScanned: @escaping (String) -> Void) {
        self.onScanned = onScanned
    }

    public var body: some View {
        if let reason = unavailableReason {
            VStack(spacing: 8) {
                Image(systemName: "camera.fill")
                    .font(.title2)
                    .foregroundStyle(.secondary)
                Text(reason)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 180)
            .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 14))
        } else {
            QrScannerRepresentable(
                onScanned: onScanned,
                onUnavailable: { unavailableReason = $0 }
            )
            .frame(height: 240)
            .clipShape(RoundedRectangle(cornerRadius: 14))
        }
    }
}

private struct QrScannerRepresentable: UIViewRepresentable {
    let onScanned: (String) -> Void
    let onUnavailable: (String) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(onScanned: onScanned)
    }

    func makeUIView(context: Context) -> ScannerPreviewView {
        let view = ScannerPreviewView()
        guard let device = AVCaptureDevice.default(for: .video) else {
            DispatchQueue.main.async {
                onUnavailable("No camera available (paste QR payload below on Simulator).")
            }
            return view
        }

        let session = AVCaptureSession()
        do {
            let input = try AVCaptureDeviceInput(device: device)
            if session.canAddInput(input) {
                session.addInput(input)
            }
            let output = AVCaptureMetadataOutput()
            if session.canAddOutput(output) {
                session.addOutput(output)
                output.setMetadataObjectsDelegate(context.coordinator, queue: .main)
                output.metadataObjectTypes = [.qr]
            }
            view.previewLayer.session = session
            view.previewLayer.videoGravity = .resizeAspectFill
            context.coordinator.session = session
            DispatchQueue.global(qos: .userInitiated).async {
                session.startRunning()
            }
        } catch {
            DispatchQueue.main.async {
                onUnavailable("Camera permission needed—or paste the QR payload below.")
            }
        }
        return view
    }

    func updateUIView(_ uiView: ScannerPreviewView, context: Context) {}

    static func dismantleUIView(_ uiView: ScannerPreviewView, coordinator: Coordinator) {
        coordinator.stop()
    }

    final class Coordinator: NSObject, AVCaptureMetadataOutputObjectsDelegate, @unchecked Sendable {
        let onScanned: (String) -> Void
        var session: AVCaptureSession?
        private var didFire = false

        init(onScanned: @escaping (String) -> Void) {
            self.onScanned = onScanned
        }

        func stop() {
            let s = session
            session = nil
            DispatchQueue.global(qos: .userInitiated).async {
                s?.stopRunning()
            }
        }

        func metadataOutput(
            _ output: AVCaptureMetadataOutput,
            didOutput metadataObjects: [AVMetadataObject],
            from connection: AVCaptureConnection
        ) {
            guard !didFire,
                  let obj = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
                  let str = obj.stringValue,
                  !str.isEmpty
            else { return }
            didFire = true
            stop()
            onScanned(str)
        }
    }
}

private final class ScannerPreviewView: UIView {
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
}
#endif
