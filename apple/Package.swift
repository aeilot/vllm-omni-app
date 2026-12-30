// swift-tools-version: 6.0
import PackageDescription

// Run build-core.sh first. It creates the framework and the generated sources.
let package = Package(
    name: "OmniCore",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [
        .library(name: "OmniCore", targets: ["OmniCore"]),
        .library(name: "OmniAudio", targets: ["OmniAudio"]),
        .library(name: "OmniUI", targets: ["OmniUI"]),
    ],
    targets: [
        .binaryTarget(name: "OmniCoreFFI", path: ".build-core/OmniCoreFFI.xcframework"),
        .target(
            name: "OmniCore",
            dependencies: ["OmniCoreFFI"],
            linkerSettings: [.linkedFramework("Security")]
        ),
        .target(name: "OmniAudio", dependencies: ["OmniCore"]),
        .target(name: "OmniUI", dependencies: ["OmniAudio"]),
        .executableTarget(name: "omni-talk", dependencies: ["OmniAudio"]),
        .testTarget(name: "OmniCoreTests", dependencies: ["OmniCore", "OmniAudio", "OmniUI"]),
    ]
)
