import SwiftUI
@preconcurrency import SubverseCoreFFI

#if os(iOS)
import UIKit
private typealias PlatformImage = UIImage
#elseif os(macOS)
import AppKit
private typealias PlatformImage = NSImage
#endif

private let maxMercatorLat: Double = 85.05112878
private let minMapZoom: Double = 1.0
private let maxMapZoom: Double = 18.0
private let mapTilePx: Double = 256.0

private final class AppleMapTileImageCache: @unchecked Sendable {
    static let shared = AppleMapTileImageCache()
    private let cache = NSCache<NSString, CGImageBox>()

    private init() {
        cache.countLimit = 384
    }

    func cachedCgImage(forKey key: String) -> CGImage? {
        cache.object(forKey: key as NSString)?.image
    }

    func cgImage(forKey key: String, pngBytes: Data) -> CGImage? {
        let nsKey = key as NSString
        if let hit = cache.object(forKey: nsKey) {
            return hit.image
        }
        guard !pngBytes.isEmpty else { return nil }
        #if os(iOS)
        guard let cg = UIImage(data: pngBytes)?.cgImage else { return nil }
        #elseif os(macOS)
        guard let ns = NSImage(data: pngBytes),
              let cg = ns.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else { return nil }
        #endif
        cache.setObject(CGImageBox(image: cg), forKey: nsKey)
        return cg
    }
}

private final class ConflatedTileQueryRunner: @unchecked Sendable {
    private let lock = NSLock()
    private var pending: MapViewportQuery?
    private var running = false

    func submit(
        _ query: MapViewportQuery,
        pubKey: String,
        queryFn: @escaping @Sendable (MapViewportQuery) -> [MapRenderedTile],
        onCompleted: @MainActor @escaping ([MapRenderedTile], Bool) -> Void
    ) {
        lock.lock()
        pending = query
        if running {
            lock.unlock()
            return
        }
        running = true
        lock.unlock()

        Task.detached(priority: .userInitiated) { [weak self] in
            while let self = self {
                self.lock.lock()
                guard let q = self.pending else {
                    self.running = false
                    self.lock.unlock()
                    return
                }
                self.pending = nil
                self.lock.unlock()

                let fetched = queryFn(q)
                var addedAny = false
                for t in fetched where !t.pngBytes.isEmpty {
                    let key = "\(pubKey):\(t.sourceZ):\(t.sourceX):\(t.sourceY)"
                    if AppleMapTileImageCache.shared.cachedCgImage(forKey: key) == nil {
                        if AppleMapTileImageCache.shared.cgImage(forKey: key, pngBytes: t.pngBytes) != nil {
                            addedAny = true
                        }
                    }
                }
                await onCompleted(fetched, addedAny)
            }
        }
    }
}

private final class CGImageBox {
    let image: CGImage
    init(image: CGImage) { self.image = image }
}

private func clampMercatorLat(_ lat: Double) -> Double {
    guard lat.isFinite else { return 0.0 }
    return min(max(lat, -maxMercatorLat), maxMercatorLat)
}

private func wrapMercatorLon(_ lon: Double) -> Double {
    guard lon.isFinite else { return 0.0 }
    var w = ((lon + 180.0).truncatingRemainder(dividingBy: 360.0) + 360.0)
        .truncatingRemainder(dividingBy: 360.0) - 180.0
    if w >= 180.0 { w -= 360.0 }
    return w
}

private func latLonToWorldPx(lat: Double, lon: Double, zoom: Double) -> (Double, Double) {
    let clat = clampMercatorLat(lat)
    let wlon = wrapMercatorLon(lon)
    let z = min(max(zoom, 0.0), maxMapZoom)
    let worldPx = mapTilePx * pow(2.0, z)
    let x = ((wlon + 180.0) / 360.0) * worldPx
    let latRad = clat * .pi / 180.0
    let mercY = (1.0 - log(tan(latRad) + 1.0 / cos(latRad)) / .pi) * 0.5
    let y = min(max(mercY * worldPx, 0.0), worldPx)
    return (x, y)
}

private func worldPxToLatLon(wx: Double, wy: Double, zoom: Double) -> (Double, Double) {
    let z = min(max(zoom, 0.0), maxMapZoom)
    let worldPx = mapTilePx * pow(2.0, z)
    let normX = ((wx / worldPx).truncatingRemainder(dividingBy: 1.0) + 1.0)
        .truncatingRemainder(dividingBy: 1.0)
    let normY = min(max(wy / worldPx, 0.0), 1.0)
    let lon = normX * 360.0 - 180.0
    let n = Double.pi * (1.0 - 2.0 * normY)
    let lat = atan(sinh(n)) * 180.0 / .pi
    return (clampMercatorLat(lat), wrapMercatorLon(lon))
}

private func wrappedWorldDeltaX(wx: Double, cx: Double, worldPx: Double) -> Double {
    guard worldPx > 0.0 else { return wx - cx }
    return (((wx - cx + worldPx * 0.5).truncatingRemainder(dividingBy: worldPx) + worldPx)
        .truncatingRemainder(dividingBy: worldPx)) - worldPx * 0.5
}

private func parseColorHex(_ hex: String?) -> Color? {
    guard let raw = hex?.trimmingCharacters(in: .whitespacesAndNewlines) else { return nil }
    let clean = raw.hasPrefix("#") ? String(raw.dropFirst()) : raw
    guard clean.count == 6, let val = UInt64(clean, radix: 16) else { return nil }
    let r = Double((val >> 16) & 0xFF) / 255.0
    let g = Double((val >> 8) & 0xFF) / 255.0
    let b = Double(val & 0xFF) / 255.0
    return Color(red: r, green: g, blue: b)
}

/// Interactive SwiftUI Web Mercator OpenStreetMap card with pan/magnify gestures, QuadKey progressive
/// tile fallback cropping, custom-icon markers, track polylines, and Google Maps-style Place Card.
struct MapCardView: View {
    let mapId: String
    let title: String
    let initialCenterLat: Double
    let initialCenterLon: Double
    let initialZoom: Double
    let tilePublisher: String?
    let tileRootStreamId: String?
    let markers: [UiMapMarker]
    let tracks: [UiMapTrack]
    let itemHandle: String?
    let onStack: Bool
    let isEmbedded: Bool
    let nodeMap: [UInt32: UiNode]
    let callbacks: UiRenderCallbacks

    @State private var centerLat: Double
    @State private var centerLon: Double
    @State private var zoom: Double
    @State private var dragStartCenter: (Double, Double)?
    @State private var magnifyStartZoom: Double?
    @State private var selectedMarkerId: String?
    @State private var viewportSize: CGSize = CGSize(width: 560, height: 300)
    @State private var renderedTiles: [MapRenderedTile] = []
    @State private var isExpandedSheet: Bool = false
    @State private var convergenceTick: Int = 0
    @State private var cacheRev: Int = 0
    @State private var queryRunner = ConflatedTileQueryRunner()

    init(
        mapId: String,
        title: String,
        initialCenterLat: Double,
        initialCenterLon: Double,
        initialZoom: Double,
        tilePublisher: String?,
        tileRootStreamId: String?,
        markers: [UiMapMarker],
        tracks: [UiMapTrack],
        itemHandle: String?,
        onStack: Bool,
        isEmbedded: Bool = false,
        nodeMap: [UInt32: UiNode],
        callbacks: UiRenderCallbacks
    ) {
        self.mapId = mapId
        self.title = title
        self.initialCenterLat = initialCenterLat
        self.initialCenterLon = initialCenterLon
        self.initialZoom = initialZoom
        self.tilePublisher = tilePublisher
        self.tileRootStreamId = tileRootStreamId
        self.markers = markers
        self.tracks = tracks
        self.itemHandle = itemHandle
        self.onStack = onStack
        self.isEmbedded = isEmbedded
        self.nodeMap = nodeMap
        self.callbacks = callbacks
        _centerLat = State(initialValue: initialCenterLat)
        _centerLon = State(initialValue: initialCenterLon)
        _zoom = State(initialValue: min(max(initialZoom, minMapZoom), maxMapZoom))
    }

    var body: some View {
        Group {
            if isEmbedded {
                mapSurface(height: 230, fullscreen: false)
                    .clipShape(RoundedRectangle(cornerRadius: 12))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12)
                            .strokeBorder(.quaternary, lineWidth: 1)
                    )
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Text("🗺️")
                        VStack(alignment: .leading, spacing: 1) {
                            Text(title.isEmpty ? "Map" : title)
                                .font(.subheadline.weight(.semibold))
                                .lineLimit(1)
                            Text(subtitleSummary)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button {
                            isExpandedSheet = true
                        } label: {
                            Label("Expand", systemImage: "arrow.up.left.and.arrow.down.right")
                                .font(.caption)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        if let handle = itemHandle {
                            Button {
                                callbacks.onPushHandle(handle)
                            } label: {
                                Image(systemName: onStack ? "checkmark.circle.fill" : "plus.circle")
                            }
                            .buttonStyle(.borderless)
                        }
                    }

                    mapSurface(height: 300, fullscreen: false)
                        .clipShape(RoundedRectangle(cornerRadius: 12))
                }
                .padding(10)
                .background(.quaternary.opacity(0.28), in: RoundedRectangle(cornerRadius: 14))
            }
        }
        .onDisappear {
            callbacks.onCloseMapViewport?(mapId)
        }
        .sheet(isPresented: $isExpandedSheet) {
            NavigationStack {
                mapSurface(height: nil, fullscreen: true)
                    .navigationTitle(title.isEmpty ? "Map" : title)
                    #if os(iOS)
                    .navigationBarTitleDisplayMode(.inline)
                    #endif
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("Done") { isExpandedSheet = false }
                        }
                    }
            }
            #if os(macOS)
            .frame(minWidth: 760, minHeight: 540)
            #endif
        }
    }

    private var subtitleSummary: String {
        var parts: [String] = []
        if !markers.isEmpty {
            parts.append("\(markers.count) \(markers.count == 1 ? "place" : "places")")
        }
        if !tracks.isEmpty {
            parts.append("\(tracks.count) \(tracks.count == 1 ? "track" : "tracks")")
        }
        parts.append("z\(Int(zoom.rounded()))")
        return parts.joined(separator: " · ")
    }

    private var refreshToken: String {
        "\(mapId):\(centerLat):\(centerLon):\(zoom):\(Int(viewportSize.width)):\(Int(viewportSize.height)):\(callbacks.mapRevision):\(convergenceTick)"
    }

    private var needsSharpTiles: Bool {
        let tz = min(max(Int(zoom.rounded()), 0), 18)
        return renderedTiles.isEmpty || renderedTiles.contains { Int($0.sourceZ) < tz }
    }

    @ViewBuilder
    private func mapSurface(height: CGFloat?, fullscreen: Bool) -> some View {
        GeometryReader { geo in
            let sz = geo.size
            ZStack {
                Canvas { context, size in
                    drawTilesAndTracks(context: &context, size: size)
                }
                .background(Color(red: 0.10, green: 0.15, blue: 0.20))
                .contentShape(Rectangle())
                .onTapGesture(count: 2) {
                    zoom = min(zoom + 1.0, maxMapZoom)
                }
                .onTapGesture {
                    selectedMarkerId = nil
                }
                .gesture(
                    DragGesture(minimumDistance: 2)
                        .onChanged { val in
                            let base = dragStartCenter ?? latLonToWorldPx(lat: centerLat, lon: centerLon, zoom: zoom)
                            if dragStartCenter == nil { dragStartCenter = base }
                            let (nlat, nlon) = worldPxToLatLon(
                                wx: base.0 - Double(val.translation.width),
                                wy: base.1 - Double(val.translation.height),
                                zoom: zoom
                            )
                            centerLat = nlat
                            centerLon = nlon
                        }
                        .onEnded { _ in
                            dragStartCenter = nil
                        }
                )
                .simultaneousGesture(
                    MagnifyGesture()
                        .onChanged { val in
                            let startZ = magnifyStartZoom ?? zoom
                            if magnifyStartZoom == nil { magnifyStartZoom = startZ }
                            let mag = max(Double(val.magnification), 0.05)
                            let dz = log(mag) / log(2.0)
                            zoom = min(max(startZ + dz, minMapZoom), maxMapZoom)
                        }
                        .onEnded { _ in
                            magnifyStartZoom = nil
                        }
                )

                // Custom-icon Marker Overlay
                markerOverlay(size: sz)

                // Floating Zoom / Fit Controls
                VStack(spacing: 6) {
                    Button("+") {
                        zoom = min(floor(zoom) + 1.0, maxMapZoom)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)

                    Button("−") {
                        zoom = max(ceil(zoom) - 1.0, minMapZoom)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    if !markers.isEmpty || !tracks.isEmpty {
                        Button("⊡") {
                            centerLat = initialCenterLat
                            centerLon = initialCenterLon
                            zoom = min(max(initialZoom, minMapZoom), maxMapZoom)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }

                    if !fullscreen {
                        Button("⛶") {
                            isExpandedSheet = true
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
                .padding(10)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)

                // Attribution or Place Card Sheet
                if let selId = selectedMarkerId,
                   let marker = markers.first(where: { $0.markerId == selId }) {
                    placeCardOverlay(marker: marker)
                        .padding(fullscreen ? 16 : 8)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                } else {
                    Text(renderedTiles.isEmpty ? "Syncing tiles… · © OpenStreetMap" : "© OpenStreetMap")
                        .font(.caption2)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 5))
                        .padding(8)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                }
            }
            .onAppear {
                if sz.width > 1 && sz.height > 1 {
                    viewportSize = sz
                }
            }
            .onChange(of: sz) { _, next in
                if next.width > 1 && next.height > 1 {
                    viewportSize = next
                }
            }
            .onChange(of: refreshToken, initial: true) { _, _ in
                guard let queryFn = callbacks.onQueryMapTiles else { return }
                let q = MapViewportQuery(
                    mapId: mapId,
                    centerLat: centerLat,
                    centerLon: centerLon,
                    zoom: zoom,
                    widthPx: UInt32(min(4096, max(128, Int(viewportSize.width.rounded()) + 512))),
                    heightPx: UInt32(min(4096, max(128, Int(viewportSize.height.rounded()) + 512))),
                    tilePublisher: tilePublisher,
                    tileRootStreamId: tileRootStreamId
                )
                let pubKey = tilePublisher ?? ""
                queryRunner.submit(q, pubKey: pubKey, queryFn: queryFn) { tiles, addedAny in
                    renderedTiles = tiles
                    if addedAny {
                        cacheRev &+= 1
                    }
                }
            }
            .task(id: "\(mapId):\(centerLat):\(centerLon):\(Int(zoom.rounded())):\(needsSharpTiles)") {
                guard needsSharpTiles else { return }
                for tick in 0..<60 {
                    let ns: UInt64 = tick < 6 ? 450_000_000 : 1_200_000_000
                    try? await Task.sleep(nanoseconds: ns)
                    if Task.isCancelled || !needsSharpTiles { return }
                    convergenceTick &+= 1
                }
            }
        }
        .frame(height: height)
    }

    private func drawTilesAndTracks(context: inout GraphicsContext, size: CGSize) {
        let w = Double(size.width)
        let h = Double(size.height)
        guard w > 1.0 && h > 1.0 else { return }

        _ = cacheRev
        let targetZ = min(max(Int(zoom.rounded()), 0), 18)
        let scale = pow(2.0, zoom - Double(targetZ))
        let tileDraw = mapTilePx * scale
        let worldZPx = mapTilePx * Double(1 << targetZ)
        let (cxZ, cyZ) = latLonToWorldPx(lat: centerLat, lon: centerLon, zoom: Double(targetZ))
        let pubKey = tilePublisher ?? ""

        let n = 1 << targetZ
        let halfWZ = (w * 0.5) / scale
        let halfHZ = (h * 0.5) / scale
        let minTxRaw = Int(floor((cxZ - halfWZ) / mapTilePx))
        var maxTxRaw = Int(floor((cxZ + halfWZ) / mapTilePx))
        if maxTxRaw - minTxRaw >= n {
            maxTxRaw = minTxRaw + n - 1
        }
        let maxIdx = max(0, n - 1)
        let minTy = min(max(Int(floor((cyZ - halfHZ) / mapTilePx)), 0), maxIdx)
        let maxTy = min(max(Int(floor((cyZ + halfHZ) / mapTilePx)), 0), maxIdx)

        for ty in minTy...maxTy {
            for txRaw in minTxRaw...maxTxRaw {
                let tx = ((txRaw % n) + n) % n
                var resolvedCg: CGImage?
                var resolvedShift = 0
                for ancZ in stride(from: targetZ, through: 0, by: -1) {
                    let shift = targetZ - ancZ
                    let ax = tx >> shift
                    let ay = ty >> shift
                    let key = "\(pubKey):\(ancZ):\(ax):\(ay)"
                    if let hit = AppleMapTileImageCache.shared.cachedCgImage(forKey: key) {
                        resolvedCg = hit
                        resolvedShift = shift
                        break
                    }
                }
                guard let fullCg = resolvedCg else { continue }
                let cgToDraw: CGImage
                if resolvedShift == 0 {
                    cgToDraw = fullCg
                } else {
                    let span = CGFloat(1 << resolvedShift)
                    let mask = (1 << resolvedShift) - 1
                    let subX = CGFloat(tx & mask)
                    let subY = CGFloat(ty & mask)
                    let bw = CGFloat(fullCg.width)
                    let bh = CGFloat(fullCg.height)
                    let cropRect = CGRect(
                        x: (subX / span) * bw,
                        y: (subY / span) * bh,
                        width: max(1.0, (1.0 / span) * bw),
                        height: max(1.0, (1.0 / span) * bh)
                    ).integral
                    cgToDraw = fullCg.cropping(to: cropRect) ?? fullCg
                }

                let txZ = Double(tx) * mapTilePx
                let tyZ = Double(ty) * mapTilePx
                let dcx = wrappedWorldDeltaX(wx: txZ + 128.0, cx: cxZ, worldPx: worldZPx)
                let dstRect = CGRect(
                    x: w * 0.5 + (dcx - 128.0) * scale,
                    y: h * 0.5 + (tyZ - cyZ) * scale,
                    width: ceil(tileDraw + 0.5),
                    height: ceil(tileDraw + 0.5)
                )
                context.draw(
                    Image(decorative: cgToDraw, scale: 1.0),
                    in: dstRect
                )
            }
        }

        let worldContPx = mapTilePx * pow(2.0, zoom)
        let (cxCont, cyCont) = latLonToWorldPx(lat: centerLat, lon: centerLon, zoom: zoom)
        for track in tracks where track.points.count >= 2 {
            var path = Path()
            var prevSx: Double?
            for pt in track.points {
                let (wx, wy) = latLonToWorldPx(lat: pt.lat, lon: pt.lon, zoom: zoom)
                let dx = wrappedWorldDeltaX(wx: wx, cx: cxCont, worldPx: worldContPx)
                let sx = w * 0.5 + dx
                let sy = h * 0.5 + (wy - cyCont)
                if let psx = prevSx, abs(sx - psx) <= w * 0.75 {
                    path.addLine(to: CGPoint(x: sx, y: sy))
                } else {
                    path.move(to: CGPoint(x: sx, y: sy))
                }
                prevSx = sx
            }
            let strokeColor = parseColorHex(track.colorHex) ?? .accentColor
            context.stroke(path, with: .color(.black.opacity(0.38)), lineWidth: 5.5)
            context.stroke(path, with: .color(strokeColor), lineWidth: 3.2)
        }
    }

    @ViewBuilder
    private func markerOverlay(size: CGSize) -> some View {
        let w = Double(size.width)
        let h = Double(size.height)
        let worldContPx = mapTilePx * pow(2.0, zoom)
        let (cxCont, cyCont) = latLonToWorldPx(lat: centerLat, lon: centerLon, zoom: zoom)

        ForEach(markers, id: \.markerId) { marker in
            let (wx, wy) = latLonToWorldPx(lat: marker.lat, lon: marker.lon, zoom: zoom)
            let dx = wrappedWorldDeltaX(wx: wx, cx: cxCont, worldPx: worldContPx)
            let sx = w * 0.5 + dx
            let sy = h * 0.5 + (wy - cyCont)
            if sx >= -44 && sx <= w + 44 && sy >= -44 && sy <= h + 44 {
                let isSel = marker.markerId == selectedMarkerId
                let tint = parseColorHex(marker.colorHex) ?? .accentColor
                Button {
                    selectedMarkerId = marker.markerId
                } label: {
                    VStack(spacing: 2) {
                        Text(marker.icon.isEmpty ? "📍" : marker.icon)
                            .font(.system(size: isSel ? 18 : 15))
                            .frame(width: isSel ? 38 : 32, height: isSel ? 38 : 32)
                            .background(
                                Circle()
                                    .fill(isSel ? tint : Color.primary.opacity(0.12))
                                    .background(.regularMaterial, in: Circle())
                            )
                            .overlay(
                                Circle().stroke(isSel ? Color.white : tint, lineWidth: isSel ? 2.5 : 1.8)
                            )
                            .shadow(radius: isSel ? 5 : 2)
                        if isSel || zoom >= 11.5 || markers.count <= 8 {
                            Text(marker.title)
                                .font(.caption2.weight(isSel ? .bold : .medium))
                                .lineLimit(1)
                                .padding(.horizontal, 5)
                                .padding(.vertical, 1)
                                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 5))
                        }
                    }
                }
                .buttonStyle(.plain)
                .position(x: sx, y: sy)
            }
        }
    }

    @ViewBuilder
    private func placeCardOverlay(marker: UiMapMarker) -> some View {
        let coordStr = String(format: "%.5f, %.5f", marker.lat, marker.lon)
        let docTarget: (String, String?)? = {
            guard let docIdx = marker.docNode, let dn = nodeMap[docIdx] else { return nil }
            if case .document(let docId, _, _, _, _, _, _, _, _, _, _, _, _, _) = dn.kind {
                return (docId, dn.itemHandle)
            }
            return nil
        }()

        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text(marker.icon.isEmpty ? "📍" : marker.icon)
                    .font(.title3)
                VStack(alignment: .leading, spacing: 1) {
                    Text(marker.title)
                        .font(.subheadline.weight(.bold))
                        .lineLimit(1)
                    if !marker.subtitle.isEmpty {
                        Text(marker.subtitle)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                Spacer()
                if let handle = marker.itemHandle {
                    Button {
                        callbacks.onPushHandle(handle)
                    } label: {
                        Image(systemName: "plus.circle")
                    }
                    .buttonStyle(.borderless)
                }
                Button {
                    selectedMarkerId = nil
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.borderless)
            }

            if !marker.summaryMarkdown.isEmpty {
                let preview = marker.summaryMarkdown
                    .replacingOccurrences(of: "**", with: "")
                    .replacingOccurrences(of: "`", with: "")
                    .components(separatedBy: .newlines)
                    .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("[Read linked article]") }
                    .map { $0.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "- ", with: "") }
                    .filter { !$0.isEmpty }
                    .joined(separator: " · ")
                if !preview.isEmpty {
                    Text(preview)
                        .font(.caption)
                        .lineLimit(2)
                }
            }

            HStack {
                Button(coordStr) {
                    callbacks.onCopyText("Coordinates", coordStr)
                    centerLat = marker.lat
                    centerLon = marker.lon
                    zoom = max(zoom, 14.0)
                }
                .font(.caption2.monospaced())
                .buttonStyle(.borderless)

                Spacer()

                if let cit = marker.citationTarget, !cit.isEmpty {
                    Button("🔗 Article") {
                        callbacks.onOpenCitation(cit, nil, marker.itemHandle)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }

                if let (docId, docHandle) = docTarget {
                    Button("📖 Details") {
                        isExpandedSheet = false
                        callbacks.onOpenDocument(docId, docHandle)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
            }
        }
        .padding(12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14))
        .shadow(radius: 6)
    }
}
