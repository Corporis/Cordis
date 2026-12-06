// swift-tools-version: 6.2
import PackageDescription

// The Apple services the GPUI desktop embeds on a Mac: the host library and
// its iCloud sync, the keychain, Credential Exchange, Handoff and trusted
// devices. Rust calls them through one JSON entry point
// (`cordis_desktop_services_v1`); nothing here draws a window.
let package = Package(
    name: "CordisDesktopServices",
    platforms: [.macOS(.v26), .iOS(.v26)],
    products: [
        .library(name: "CordisDesktopServices", type: .dynamic, targets: ["CordisDesktopServices"]),
    ],
    targets: [
        .target(name: "CordisDesktopServices"),
        .testTarget(name: "CordisDesktopServicesTests", dependencies: ["CordisDesktopServices"]),
    ]
)
