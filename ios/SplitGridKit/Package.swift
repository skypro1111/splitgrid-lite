// swift-tools-version: 6.0
// The logic of SplitGrid Remote for iPhone: protocol models, the view store, auth and the relay socket.
// No third-party dependencies. Runs its tests on the Mac host with `swift test`.
import PackageDescription

let package = Package(
    name: "SplitGridKit",
    platforms: [.iOS(.v18), .macOS(.v15)],
    products: [.library(name: "SplitGridKit", targets: ["SplitGridKit"])],
    targets: [
        .target(name: "SplitGridKit"),
        .testTarget(name: "SplitGridKitTests", dependencies: ["SplitGridKit"]),
    ]
)
