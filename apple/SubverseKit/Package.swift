// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "SubverseKit",
    platforms: [
        .iOS(.v18),
        .macOS(.v15),
    ],
    products: [
        .library(name: "SubverseCoreFFI", targets: ["SubverseCoreFFI"]),
        .library(name: "SubverseKit", targets: ["SubverseKit"]),
    ],
    targets: [
        .binaryTarget(
            name: "SubverseCoreFFIInternal",
            path: "../Frameworks/SubverseCoreFFI.xcframework"
        ),
        .target(
            name: "SubverseCoreFFI",
            dependencies: ["SubverseCoreFFIInternal"],
            path: "Sources/SubverseCoreFFI",
            swiftSettings: [
                .swiftLanguageMode(.v5),
            ],
            linkerSettings: [
                .linkedLibrary("resolv"),
                .linkedLibrary("z"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedFramework("CoreFoundation"),
            ]
        ),
        .target(
            name: "SubverseKit",
            dependencies: ["SubverseCoreFFI"],
            path: "Sources/SubverseKit"
        ),
        .testTarget(
            name: "SubverseKitTests",
            dependencies: ["SubverseKit"],
            path: "Tests/SubverseKitTests"
        ),
    ]
)
