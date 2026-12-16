// swift-tools-version: 5.9
import PackageDescription
let package = Package(name: "DesktopBridge", platforms: [.macOS(.v14)], targets: [
 .target(name:"BridgeCore",path:"Sources"),
 .executableTarget(name:"EABridge",dependencies:["BridgeCore"],path:"Bridge"),
 .executableTarget(name:"EAFixture",path:"Fixture"),
 .testTarget(name:"BridgeTests",dependencies:["BridgeCore"],path:"Tests")
])
