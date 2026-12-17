import AppKit
import BridgeCore
import Darwin
import SystemConfiguration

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
if Bundle.main.infoDictionary?["EAFixturePilot"] as? Bool == true {
  guard let expected = Bundle.main.infoDictionary?["EATestMachine"] as? String,
    !expected.isEmpty, SCDynamicStoreCopyLocalHostName(nil) as String? == expected
  else { exit(77) }
}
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
  private var generation: UInt64 = 0
  @objc func selfCheck() { verifyFixture(capture: false) }
  @objc func checkCapture() { verifyFixture(capture: true) }
  @objc func checkInput() { verifyFixture(capture: false, input: true) }
  func verifyFixture(capture: Bool, input: Bool = false) {
    guard Bundle.main.infoDictionary?["EAFixturePilot"] as? Bool == true,
      let team = Bundle.main.infoDictionary?["EATeam"] as? String,
      monitoring, Health.probe().status == "unpaired"
    else {
      check()
      return
    }
    let a = NSAlert()
    a.messageText = label(input ? "verifyInput" : capture ? "verifyCapture" : "verify")
    a.addButton(withTitle: label("cancel"))
    a.addButton(withTitle: label(input ? "input" : capture ? "capture" : "fixture"))
    guard a.runModal() == .alertSecondButtonReturn else { return }
    generation += 1
    let current = generation
    owner.giveBack(clean: true)
    do { try owner.grant(current, ms: 2000) } catch {
      stop()
      return
    }
    Task { @MainActor in
      do {
        try await Task.sleep(for: .milliseconds(300))
        try owner.accept(current, seq: 1)
        let driver = try FixtureDriver(owner: owner, epoch: current, team: team)
        let dir = try FileManager.default.url(
          for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        ).appendingPathComponent("com.enterpriseagent.bridge/receipts")
        let journal = try ReceiptStore(dir)
        guard try journal.ready() else {
          self.stop()
          item.button?.title = label("review")
          return
        }
        if input {
          try await journal.performProbe(UUID()) { try await driver.inputCheck() }
        } else if capture {
          try await driver.checkWindowCapture()
        } else {
          try journal.perform(UUID()) {
            do {
              try driver.reversibleCheck()
              return true
            } catch { return false }
          }
        }
        owner.stop()
        item.button?.title = label("verified")
      } catch { self.stop() }
    }
  }
  @objc func stop() {
    owner.stop()
    item.button?.title = label("paused")
  }
  @objc func check() {
    let a = NSAlert()
    a.messageText = label(Health.probe().status)
    if monitoring {
      let stats = owner.takeoverSummary()
      let latency = stats.p95.map { String($0) + " ms" } ?? "—"
      a.informativeText = label(monitoring && owner.status == "unpaired" ? "testReady" : owner.status) + "\n" + label("takeoverStats") + " (n=\(stats.count)) p95 " + latency
    }
    a.runModal()
  }
  @objc func reconcile() {
    stop()
    guard Bundle.main.infoDictionary?["EAFixturePilot"] as? Bool == true else { return }
    do {
      let root = try FileManager.default.url(
        for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
      ).appendingPathComponent("com.enterpriseagent.bridge/receipts")
      let journal = try ReceiptStore(root)
      let alert = NSAlert()
      guard let id = try journal.unresolved().first else {
        alert.messageText = label("nothingPending")
        alert.runModal()
        return
      }
      alert.messageText = label("reviewLocal")
      alert.informativeText = id.uuidString + "\n" + label("reviewProof")
      let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 350, height: 26))
      field.placeholderString = "SHA-256"
      alert.accessoryView = field
      alert.addButton(withTitle: label("cancel"))
      alert.addButton(withTitle: label("recordReview"))
      guard alert.runModal() == .alertSecondButtonReturn else { return }
      try journal.review(id, proof: field.stringValue.lowercased())
      item.button?.title = try journal.ready() ? label("paused") : label("review")
    } catch { item.button?.title = label("review") }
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
      if Bundle.main.infoDictionary?["EAFixturePilot"] as? Bool == true {
        guard let root = try? FileManager.default.url(
          for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        ).appendingPathComponent("com.enterpriseagent.bridge/receipts"),
          (try? ReceiptStore(root).ready()) == true
        else {
          stop()
          item.button?.title = label("review")
          return
        }
      }
      owner.giveBack(clean: true)
      item.button?.title = label(monitoring && owner.status == "unpaired" ? "testReady" : owner.status)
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
if Bundle.main.infoDictionary?["EAFixturePilot"] as? Bool == true {
  menu.addItem(withTitle: label("reviewLocal"), action: #selector(Menu.reconcile), keyEquivalent: "u").target = delegate
  menu.addItem(withTitle: label("input"), action: #selector(Menu.checkInput), keyEquivalent: "")
    .target = delegate
  menu.addItem(withTitle: label("capture"), action: #selector(Menu.checkCapture), keyEquivalent: "")
    .target = delegate
  menu.addItem(withTitle: label("fixture"), action: #selector(Menu.selfCheck), keyEquivalent: "")
    .target = delegate
}
item.menu = menu
delegate.stop()
let monitoring = (try? monitor.start()) != nil
let peer = TrustedConnection(
  team: Bundle.main.infoDictionary?["EATeam"] as? String ?? "", owner: owner,
  pilot: Pilot(owner: owner, monitoring: monitoring))
let listener = NSXPCListener(machServiceName: "com.enterpriseagent.bridge.control")
listener.delegate = peer
listener.resume()
app.run()
