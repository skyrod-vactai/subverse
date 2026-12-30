import SwiftUI
@preconcurrency import SubverseCoreFFI

#if os(iOS)
import UIKit
#elseif os(macOS)
import AppKit
#endif

public extension Color {
    /// Converts a `0xAARRGGBB` `UInt32` (as emitted by `subverse_core::visual_hash`) to SwiftUI `Color`.
    init(argb: UInt32) {
        let a = Double((argb >> 24) & 0xFF) / 255.0
        let r = Double((argb >> 16) & 0xFF) / 255.0
        let g = Double((argb >> 8) & 0xFF) / 255.0
        let b = Double(argb & 0xFF) / 255.0
        self.init(.sRGB, red: r, green: g, blue: b, opacity: a)
    }
}

/// Deterministic geometric portrait rendered from `subverse_core::visual_hash_portrait(id:)`,
/// matching Desktop (`desktop/src/visual_hash.rs`) and Android (`VisualHashBadge.kt`).
public struct VisualHashAvatar: View {
    public let rootId: String
    public let size: CGFloat

    public init(rootId: String, size: CGFloat = 36) {
        self.rootId = rootId
        self.size = size
    }

    public var body: some View {
        let portrait = visualHashPortrait(id: rootId)
        Canvas { ctx, canvasSize in
            let side = max(min(canvasSize.width, canvasSize.height), 1)
            let s = side / 64.0
            let ox = (canvasSize.width - side) * 0.5
            let oy = (canvasSize.height - side) * 0.5

            func px(_ x: CGFloat) -> CGFloat { ox + x * s }
            func py(_ y: CGFloat) -> CGFloat { oy + y * s }
            func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: px(x), y: py(y)) }
            func stroke(_ w: CGFloat) -> StrokeStyle {
                StrokeStyle(lineWidth: max(w * s, 0.8), lineCap: .round, lineJoin: .round)
            }
            func circlePath(cx: CGFloat, cy: CGFloat, r: CGFloat) -> Path {
                Path(ellipseIn: CGRect(x: px(cx - r), y: py(cy - r), width: r * 2 * s, height: r * 2 * s))
            }

            let bg = Color(argb: portrait.bgArgb)
            let shirt = Color(argb: portrait.shirtArgb)
            let skin = Color(argb: portrait.skinArgb)
            let hair = Color(argb: portrait.hairArgb)
            let ink = Color(argb: portrait.inkArgb)
            let cheek = Color(argb: portrait.cheekArgb)

            // 1. Circular badge backdrop
            ctx.fill(circlePath(cx: 32, cy: 32, r: 31), with: .color(bg))

            // 2. Behind hair (afro halo or sleek bob)
            switch portrait.hairStyle {
            case 6:
                ctx.fill(circlePath(cx: 32, cy: 29, r: 23.5), with: .color(hair))
            case 4:
                var p = Path()
                p.move(to: pt(11, 28))
                p.addCurve(to: pt(53, 28), control1: pt(11, 12), control2: pt(53, 12))
                p.addLine(to: pt(53, 49))
                p.addQuadCurve(to: pt(45, 45), control: pt(47, 51))
                p.addLine(to: pt(45, 26))
                p.addLine(to: pt(19, 26))
                p.addLine(to: pt(19, 45))
                p.addQuadCurve(to: pt(11, 49), control: pt(17, 51))
                p.closeSubpath()
                ctx.fill(p, with: .color(hair))
            default:
                break
            }

            // 3. Shoulders
            var shoulders = Path()
            shoulders.move(to: pt(10, 64))
            shoulders.addCurve(to: pt(54, 64), control1: pt(13, 50), control2: pt(51, 50))
            shoulders.closeSubpath()
            ctx.fill(shoulders, with: .color(shirt))

            // 4. Head shape
            switch portrait.headShape {
            case 0:
                ctx.fill(circlePath(cx: 32, cy: 34, r: 18.5), with: .color(skin))
            case 1:
                ctx.fill(
                    Path(ellipseIn: CGRect(x: px(15.5), y: py(14), width: 33 * s, height: 40 * s)),
                    with: .color(skin)
                )
            default:
                ctx.fill(
                    Path(roundedRect: CGRect(x: px(14.5), y: py(15), width: 35 * s, height: 38 * s), cornerRadius: 12 * s),
                    with: .color(skin)
                )
            }

            // 5. Nose / cheek accents
            switch portrait.accentStyle {
            case 0:
                var nose = Path()
                nose.move(to: pt(32, 34.5))
                nose.addLine(to: pt(30.5, 38))
                nose.addLine(to: pt(33.5, 38))
                nose.closeSubpath()
                ctx.fill(nose, with: .color(ink.opacity(0.55)))
            case 1 where portrait.mouthStyle != 3:
                let c = cheek.opacity(0.65)
                ctx.fill(circlePath(cx: 20.5, cy: 38.5, r: 2.6), with: .color(c))
                ctx.fill(circlePath(cx: 43.5, cy: 38.5, r: 2.6), with: .color(c))
            case 2 where portrait.mouthStyle != 3:
                let f = ink.opacity(0.55)
                ctx.fill(circlePath(cx: 20, cy: 38, r: 1.0), with: .color(f))
                ctx.fill(circlePath(cx: 23, cy: 39.5, r: 1.0), with: .color(f))
                ctx.fill(circlePath(cx: 44, cy: 38, r: 1.0), with: .color(f))
                ctx.fill(circlePath(cx: 41, cy: 39.5, r: 1.0), with: .color(f))
            default:
                break
            }

            // 6. Eyes & eyewear
            switch portrait.eyeStyle {
            case 0:
                let st = stroke(2.2)
                ctx.stroke(circlePath(cx: 24.5, cy: 32.5, r: 5.5), with: .color(ink), style: st)
                ctx.stroke(circlePath(cx: 39.5, cy: 32.5, r: 5.5), with: .color(ink), style: st)
                var bridge = Path()
                bridge.move(to: pt(30, 32.5))
                bridge.addLine(to: pt(34, 32.5))
                ctx.stroke(bridge, with: .color(ink), style: st)
                ctx.fill(circlePath(cx: 24.5, cy: 32.5, r: 1.9), with: .color(ink))
                ctx.fill(circlePath(cx: 39.5, cy: 32.5, r: 1.9), with: .color(ink))
            case 1:
                let st = stroke(2.2)
                ctx.stroke(
                    Path(roundedRect: CGRect(x: px(19), y: py(28), width: 10.5 * s, height: 8 * s), cornerRadius: 2 * s),
                    with: .color(ink),
                    style: st
                )
                ctx.stroke(
                    Path(roundedRect: CGRect(x: px(34.5), y: py(28), width: 10.5 * s, height: 8 * s), cornerRadius: 2 * s),
                    with: .color(ink),
                    style: st
                )
                var bridge = Path()
                bridge.move(to: pt(29.5, 32))
                bridge.addLine(to: pt(34.5, 32))
                ctx.stroke(bridge, with: .color(ink), style: st)
                ctx.fill(circlePath(cx: 24.2, cy: 32, r: 1.8), with: .color(ink))
                ctx.fill(circlePath(cx: 39.8, cy: 32, r: 1.8), with: .color(ink))
            case 2:
                ctx.fill(
                    Path(roundedRect: CGRect(x: px(17.5), y: py(27.5), width: 12.5 * s, height: 8.5 * s), cornerRadius: 3 * s),
                    with: .color(ink)
                )
                ctx.fill(
                    Path(roundedRect: CGRect(x: px(34), y: py(27.5), width: 12.5 * s, height: 8.5 * s), cornerRadius: 3 * s),
                    with: .color(ink)
                )
                var bridge = Path()
                bridge.move(to: pt(30, 30.5))
                bridge.addLine(to: pt(34, 30.5))
                ctx.stroke(bridge, with: .color(ink), style: stroke(2.5))
                var glint = Path()
                glint.move(to: pt(20, 29))
                glint.addLine(to: pt(24, 34))
                ctx.stroke(glint, with: .color(.white.opacity(0.45)), style: stroke(1.4))
            case 3:
                ctx.fill(circlePath(cx: 24.5, cy: 32, r: 2.6), with: .color(ink))
                var wink = Path()
                wink.move(to: pt(35.5, 32.5))
                wink.addQuadCurve(to: pt(43.5, 32.5), control: pt(39.5, 28))
                ctx.stroke(wink, with: .color(ink), style: stroke(2.4))
            case 4:
                ctx.fill(circlePath(cx: 24.5, cy: 32, r: 3.4), with: .color(ink))
                ctx.fill(circlePath(cx: 39.5, cy: 32, r: 3.4), with: .color(ink))
                ctx.fill(circlePath(cx: 25.5, cy: 30.8, r: 1.2), with: .color(.white))
                ctx.fill(circlePath(cx: 40.5, cy: 30.8, r: 1.2), with: .color(.white))
            case 5:
                let st = stroke(2.4)
                var lArc = Path()
                lArc.move(to: pt(20.5, 33.5))
                lArc.addQuadCurve(to: pt(28.5, 33.5), control: pt(24.5, 28))
                var rArc = Path()
                rArc.move(to: pt(35.5, 33.5))
                rArc.addQuadCurve(to: pt(43.5, 33.5), control: pt(39.5, 28))
                ctx.stroke(lArc, with: .color(ink), style: st)
                ctx.stroke(rArc, with: .color(ink), style: st)
            case 6:
                let st = stroke(2.2)
                var lLine = Path()
                lLine.move(to: pt(20, 31))
                lLine.addLine(to: pt(29, 31))
                ctx.stroke(lLine, with: .color(ink), style: st)
                var lHalf = Path()
                lHalf.addArc(center: pt(24.5, 31), radius: 3.5 * s, startAngle: .degrees(0), endAngle: .degrees(180), clockwise: false)
                lHalf.closeSubpath()
                ctx.fill(lHalf, with: .color(ink))
                var rLine = Path()
                rLine.move(to: pt(35, 31))
                rLine.addLine(to: pt(44, 31))
                ctx.stroke(rLine, with: .color(ink), style: st)
                var rHalf = Path()
                rHalf.addArc(center: pt(39.5, 31), radius: 3.5 * s, startAngle: .degrees(0), endAngle: .degrees(180), clockwise: false)
                rHalf.closeSubpath()
                ctx.fill(rHalf, with: .color(ink))
            default:
                let st = stroke(2.2)
                var lBrow = Path()
                lBrow.move(to: pt(20, 27))
                lBrow.addQuadCurve(to: pt(28.5, 27.5), control: pt(24.5, 25))
                var rBrow = Path()
                rBrow.move(to: pt(35.5, 27.5))
                rBrow.addQuadCurve(to: pt(44, 27), control: pt(39.5, 25))
                ctx.stroke(lBrow, with: .color(ink), style: st)
                ctx.stroke(rBrow, with: .color(ink), style: st)
                ctx.fill(circlePath(cx: 24.5, cy: 32.5, r: 2.4), with: .color(ink))
                ctx.fill(circlePath(cx: 39.5, cy: 32.5, r: 2.4), with: .color(ink))
            }

            // 7. Mouth / beard
            switch portrait.mouthStyle {
            case 0:
                var smile = Path()
                smile.move(to: pt(25.5, 41.5))
                smile.addQuadCurve(to: pt(38.5, 41.5), control: pt(32, 46.5))
                ctx.stroke(smile, with: .color(ink), style: stroke(2.4))
            case 1:
                var grin = Path()
                grin.addArc(center: pt(32, 40), radius: 7 * s, startAngle: .degrees(0), endAngle: .degrees(180), clockwise: false)
                grin.closeSubpath()
                ctx.fill(grin, with: .color(ink))
            case 2:
                var stache = Path()
                stache.move(to: pt(20, 42.5))
                stache.addQuadCurve(to: pt(32, 41.5), control: pt(26, 37))
                stache.addQuadCurve(to: pt(44, 42.5), control: pt(38, 37))
                stache.addQuadCurve(to: pt(32, 42), control: pt(38, 44))
                stache.addQuadCurve(to: pt(20, 42.5), control: pt(26, 44))
                stache.closeSubpath()
                ctx.fill(stache, with: .color(hair))
                var smile = Path()
                smile.move(to: pt(28, 45.5))
                smile.addQuadCurve(to: pt(36, 45.5), control: pt(32, 47.5))
                ctx.stroke(smile, with: .color(ink), style: stroke(1.8))
            case 3:
                var beard = Path()
                beard.move(to: pt(16, 36))
                beard.addCurve(to: pt(48, 36), control1: pt(16, 55), control2: pt(48, 55))
                beard.addCurve(to: pt(32, 40), control1: pt(44, 40), control2: pt(39, 40))
                beard.addCurve(to: pt(16, 36), control1: pt(25, 40), control2: pt(20, 40))
                beard.closeSubpath()
                ctx.fill(beard, with: .color(hair))
                var opening = Path()
                opening.addArc(center: pt(32, 42.5), radius: 6 * s, startAngle: .degrees(0), endAngle: .degrees(180), clockwise: false)
                opening.closeSubpath()
                ctx.fill(opening, with: .color(skin))
            case 4:
                var cat = Path()
                cat.move(to: pt(25.5, 42))
                cat.addQuadCurve(to: pt(32, 42), control: pt(28.8, 45))
                cat.addQuadCurve(to: pt(38.5, 42), control: pt(35.2, 45))
                ctx.stroke(cat, with: .color(ink), style: stroke(2.2))
            default:
                ctx.fill(
                    Path(ellipseIn: CGRect(x: px(28.8), y: py(39), width: 6.4 * s, height: 8 * s)),
                    with: .color(ink)
                )
            }

            // 8. Front hair / cap
            switch portrait.hairStyle {
            case 0:
                var swoop = Path()
                swoop.move(to: pt(14, 29))
                swoop.addCurve(to: pt(50, 28), control1: pt(14, 14), control2: pt(50, 14))
                swoop.addCurve(to: pt(21, 27), control1: pt(44, 21), control2: pt(31, 20))
                swoop.addCurve(to: pt(14, 29), control1: pt(17, 29), control2: pt(14, 29))
                swoop.closeSubpath()
                ctx.fill(swoop, with: .color(hair))
            case 1:
                ctx.fill(circlePath(cx: 32, cy: 10.5, r: 7), with: .color(hair))
                var band = Path()
                band.move(to: pt(15, 26))
                band.addCurve(to: pt(49, 26), control1: pt(18, 15), control2: pt(46, 15))
                band.addCurve(to: pt(15, 26), control1: pt(40, 22), control2: pt(24, 22))
                band.closeSubpath()
                ctx.fill(band, with: .color(hair))
            case 2:
                ctx.fill(circlePath(cx: 15, cy: 18, r: 8), with: .color(hair))
                ctx.fill(circlePath(cx: 49, cy: 18, r: 8), with: .color(hair))
                var bangs = Path()
                bangs.move(to: pt(17, 24))
                bangs.addQuadCurve(to: pt(47, 24), control: pt(32, 18))
                bangs.addQuadCurve(to: pt(17, 24), control: pt(32, 23))
                bangs.closeSubpath()
                ctx.fill(bangs, with: .color(hair))
            case 3:
                var spikes = Path()
                spikes.move(to: pt(15, 27))
                spikes.addLine(to: pt(18, 12))
                spikes.addLine(to: pt(26, 19))
                spikes.addLine(to: pt(32, 9))
                spikes.addLine(to: pt(38, 19))
                spikes.addLine(to: pt(46, 12))
                spikes.addLine(to: pt(49, 27))
                spikes.addLine(to: pt(40, 22))
                spikes.addLine(to: pt(24, 22))
                spikes.closeSubpath()
                ctx.fill(spikes, with: .color(hair))
            case 4:
                var fringe = Path()
                fringe.move(to: pt(15, 24))
                fringe.addQuadCurve(to: pt(49, 24), control: pt(32, 16))
                fringe.addLine(to: pt(47, 26))
                fringe.addQuadCurve(to: pt(17, 26), control: pt(32, 21))
                fringe.closeSubpath()
                ctx.fill(fringe, with: .color(hair))
            case 5:
                ctx.fill(circlePath(cx: 32, cy: 8.5, r: 4.5), with: .color(hair))
                var dome = Path()
                dome.move(to: pt(14, 25))
                dome.addCurve(to: pt(50, 25), control1: pt(14, 12), control2: pt(50, 12))
                dome.closeSubpath()
                ctx.fill(dome, with: .color(shirt))
                ctx.fill(
                    Path(roundedRect: CGRect(x: px(13), y: py(21.5), width: 38 * s, height: 5.5 * s), cornerRadius: 2.75 * s),
                    with: .color(hair)
                )
            case 6:
                var edge = Path()
                edge.move(to: pt(17, 24))
                edge.addQuadCurve(to: pt(47, 24), control: pt(32, 18))
                ctx.stroke(edge, with: .color(hair), style: stroke(3))
            default:
                ctx.fill(
                    Path(roundedRect: CGRect(x: px(16), y: py(10.5), width: 32 * s, height: 12.5 * s), cornerRadius: 3.5 * s),
                    with: .color(hair)
                )
            }
        }
        .frame(width: size, height: size)
        .clipShape(Circle())
    }
}

/// Instant-read cloaked icon representing an anonymous persona session.
public struct CloakedPersonaBadge: View {
    public let size: CGFloat

    public init(size: CGFloat = 28) {
        self.size = size
    }

    public var body: some View {
        ZStack {
            Circle()
                .fill(Color.primary.opacity(0.14))
            Image(systemName: "person.fill.questionmark")
                .font(.system(size: size * 0.48, weight: .semibold))
                .foregroundStyle(.primary)
        }
        .frame(width: size, height: size)
    }
}

/// Sheet showing the full visual-hash portrait and selectable/copyable cryptographic ID.
public struct PeekIdSheet: View {
    public let label: String
    public let rawId: String
    public let showPortrait: Bool
    @Environment(\.dismiss) private var dismiss
    @State private var copied = false

    public init(label: String, rawId: String, showPortrait: Bool = true) {
        self.label = label
        self.rawId = rawId
        self.showPortrait = showPortrait
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 18) {
                if showPortrait && !rawId.isEmpty {
                    VisualHashAvatar(rootId: rawId, size: 96)
                        .shadow(radius: 3)
                }
                Text(label)
                    .font(.headline)
                Text(rawId)
                    .font(.footnote.monospaced())
                    .multilineTextAlignment(.center)
                    .padding(12)
                    .frame(maxWidth: .infinity)
                    .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
                    .textSelection(.enabled)

                Button {
                    PlatformClipboard.copy(rawId)
                    copied = true
                } label: {
                    Label(copied ? "Copied ID" : "Copy Full ID", systemImage: copied ? "checkmark" : "doc.on.doc")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
            }
            .padding(24)
            .navigationTitle("Identity Fingerprint")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .frame(minWidth: 320, minHeight: 280)
    }
}

/// Sheet presenting how a merged `signerAddress` resolved to `canonicalAddress` via mutual `same_actor_as` proofs.
public struct IdentityResolutionSheet: View {
    public let view: IdentityResolutionView
    @Environment(\.dismiss) private var dismiss
    @State private var copiedSigner = false

    public init(view: IdentityResolutionView) {
        self.view = view
    }

    public var body: some View {
        let shownTitle = view.isOwn ? "\(view.canonicalName) (You)" : view.canonicalName

        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("DISPLAYED AS")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                        HStack(spacing: 12) {
                            if !view.canonicalAddress.isEmpty {
                                VisualHashAvatar(rootId: view.canonicalAddress, size: 42)
                            }
                            VStack(alignment: .leading, spacing: 2) {
                                Text(shownTitle)
                                    .font(.headline)
                                    .textSelection(.enabled)
                                Text("Why selected: \(view.selectionReason)")
                                    .font(.caption)
                                    .foregroundStyle(Color.accentColor)
                                    .textSelection(.enabled)
                                Text(view.canonicalAddress)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .textSelection(.enabled)
                            }
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 12))

                    if view.signerAddress != view.canonicalAddress && !view.signerAddress.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("SIGNED BY STREAM AUTHOR")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.secondary)
                            HStack(spacing: 12) {
                                VisualHashAvatar(rootId: view.signerAddress, size: 36)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(view.signerName)
                                        .font(.subheadline.weight(.semibold))
                                        .textSelection(.enabled)
                                    Text(view.signerAddress)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                }
                                Spacer()
                                Button {
                                    PlatformClipboard.copy(view.signerAddress)
                                    copiedSigner = true
                                } label: {
                                    Label(copiedSigner ? "Copied" : "Copy", systemImage: copiedSigner ? "checkmark" : "doc.on.doc")
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
                    }

                    if view.members.count > 1 {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("MERGED EQUIVALENCE GROUP (\(view.members.count))")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.secondary)
                            ForEach(view.members, id: \.address) { m in
                                let tags = [
                                    m.role,
                                    m.isSigner ? "signer" : nil,
                                    m.isLocalPersona ? "local key" : nil
                                ].compactMap { $0 }.joined(separator: " · ")
                                HStack(spacing: 8) {
                                    VisualHashAvatar(rootId: m.address, size: 22)
                                    Text(m.displayName)
                                        .font(.callout.weight(.medium))
                                        .textSelection(.enabled)
                                    Text("(\(tags))")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    Text(String(m.address.prefix(10)))
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
                    }

                    if !view.proofs.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("VERIFIED MUTUAL ASSERTIONS (\(view.proofs.count))")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.secondary)
                            ForEach(Array(view.proofs.enumerated()), id: \.offset) { _, pr in
                                let lbl = pr.label.map { " · \"\($0)\"" } ?? ""
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("✓ \(pr.fromName) ──same_actor_as──▶ \(pr.toName)")
                                        .font(.caption.weight(.medium))
                                        .textSelection(.enabled)
                                    Text("role: \(pr.role)\(lbl) · scope: \(pr.scope) · \(pr.verifiedAtDisplay)")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                }
                            }
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
                    }
                }
                .padding(18)
            }
            .navigationTitle("🔗 Identity Resolution")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .frame(minWidth: 420, minHeight: 380)
    }
}

public enum PlatformClipboard {
    public static func copy(_ text: String) {
        #if os(iOS)
        UIPasteboard.general.string = text
        #elseif os(macOS)
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)
        #endif
    }
}
