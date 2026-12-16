import AppKit
import BridgeCore
import Darwin

func doctor() {
  let h = Health.probe()
  print(
    "desktop_v1", h.status,
    String(decoding: (try? JSONEncoder().encode(h)) ?? Data(), as: UTF8.self))
}
if CommandLine.arguments.contains("--doctor") {
  doctor()
  exit(0)
}
guard Bundle.main.bundleIdentifier == "com.enterpriseagent.bridge", getuid() != 0 else { exit(78) }
let fd = open(
  "/private/tmp/com.enterpriseagent.bridge.console", O_RDWR | O_CREAT | O_NOFOLLOW, 0o600)
guard fd >= 0, flock(fd, LOCK_EX | LOCK_NB) == 0 else { exit(75) }
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let owner = ConsoleOwner()
let monitor = Monitor(owner)
let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
item.button?.title = "EA"
func label(_ id: String) -> String { NSLocalizedString(id, comment: "") }
final class Menu: NSObject {
  @objc func stop() {
    owner.stop()
    item.button?.title = label("paused")
  }
  @objc func check() {
    let a = NSAlert()
    a.messageText = label(Health.probe().status)
    a.runModal()
  }
  @objc func releaseConsole() {
    guard Health.probe().status == "unpaired" else {
      check()
      return
    }
    let a = NSAlert()
    a.messageText = label("clean")
    a.addButton(withTitle: label("return"))
    a.addButton(withTitle: label("cancel"))
    if a.runModal() == .alertFirstButtonReturn {
      owner.giveBack(clean: true)
      item.button?.title = label("unpaired")
    }
  }
}
let delegate = Menu()
let menu = NSMenu()
for (key, action, shortcut) in [
  ("take", #selector(Menu.stop), "."), ("pause", #selector(Menu.stop), "p"),
  ("return", #selector(Menu.releaseConsole), "r"), ("health", #selector(Menu.check), "i"),
] {
  let entry = menu.addItem(withTitle: label(key), action: action, keyEquivalent: shortcut)
  entry.target = delegate
}
item.menu = menu
delegate.stop()
if CGPreflightListenEventAccess() { try? monitor.start() }
let peer = TrustedConnection(
  team: Bundle.main.infoDictionary?["EATeam"] as? String ?? "", owner: owner)
let listener = NSXPCListener(machServiceName: "com.enterpriseagent.bridge.control")
listener.delegate = peer
listener.resume()
app.run()
