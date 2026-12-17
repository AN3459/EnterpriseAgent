import AppKit
import BridgeCore
import ScreenCaptureKit
import Security
import SystemConfiguration

// Separate development identity and no IPC listener. Only a local operator may
// initiate this one-shot test. There is no generic application launcher.
let localID = "com.enterpriseagent.bridge.chromepilot"
let chrome = URL(fileURLWithPath: "/Applications/Google Chrome.app")
let chromeRule =
  "anchor apple generic and identifier \"com.google.Chrome\" and certificate leaf[subject.OU] = \"EQHXZ8M8AV\""

func valid(_ code: SecCode?, _ rule: String) -> Bool {
  var requirement: SecRequirement?
  guard let code,
    SecRequirementCreateWithString(rule as CFString, [], &requirement) == errSecSuccess,
    let requirement
  else { return false }
  return SecCodeCheckValidity(code, [], requirement) == errSecSuccess
}

func signedChrome(_ pid: pid_t) -> Bool {
  var code: SecCode?
  guard
    SecCodeCopyGuestWithAttributes(
      nil, [kSecGuestAttributePid as String: pid] as CFDictionary,
      [], &code) == errSecSuccess
  else { return false }
  return valid(code, chromeRule)
}

func designated() -> Bool {
  var code: SecCode?
  guard getuid() != 0, Bundle.main.bundleIdentifier == localID,
    let info = Bundle.main.infoDictionary, let machine = info["EATestMachine"] as? String,
    !machine.isEmpty, machine == (SCDynamicStoreCopyLocalHostName(nil) as String?),
    let team = info["EATeam"] as? String,
    team.range(of: "^[A-Z0-9]{10}$", options: .regularExpression) != nil,
    SecCodeCopySelf([], &code) == errSecSuccess
  else { return false }
  return valid(
    code,
    "anchor apple generic and identifier \"\(localID)\" and certificate leaf[subject.OU] = \"\(team)\""
  )
}

enum Stage: String {
  case prompt, cancelled, permission, launching, attached, windowCount, background, titleMismatch
  case selected, capturing, rechecking, saving, saved, closed, deviceUnavailable
}
@MainActor var statusFile: URL?
@MainActor func stage(_ value: Stage) {
  guard let statusFile else { return }
  try? Data((value.rawValue + "\n").utf8).write(to: statusFile, options: .atomic)
}

func label(_ key: String) -> String { NSLocalizedString(key, comment: "") }
@MainActor func alert(_ message: String, _ action: String? = nil) -> Bool {
  NSApp.activate(ignoringOtherApps: true)
  let a = NSAlert()
  a.messageText = label("chromeTitle")
  a.informativeText = label(message)
  a.addButton(withTitle: label(action == nil ? "closePilot" : "cancel"))
  if let action { a.addButton(withTitle: label(action)) }
  return a.runModal() == .alertSecondButtonReturn
}

@MainActor func selected(_ app: NSRunningApplication) async throws -> SCWindow? {
  let pid = app.processIdentifier
  let content = try await SCShareableContent.excludingDesktopWindows(
    true, onScreenWindowsOnly: true)
  let windows = content.windows.filter {
    $0.owningApplication?.processID == pid && $0.windowLayer == 0
  }
  guard windows.count == 1 else {
    stage(.windowCount)
    return nil
  }
  guard app.isActive else {
    stage(.background)
    return nil
  }
  stage(.titleMismatch)
  guard let window = windows.first,
    window.owningApplication?.bundleIdentifier == "com.google.Chrome",
    ChromeTarget.accepts(
      expected: pid, actual: window.owningApplication?.processID,
      windows: windows.count, title: window.title,
      active: app.isActive && !app.isTerminated, visible: window.isOnScreen),
    signedChrome(pid), CGPreflightScreenCaptureAccess()
  else { return nil }
  stage(.selected)
  return window
}

@MainActor func waitForClose(_ app: NSRunningApplication) {
  for _ in 0..<30 where !app.isTerminated {
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.1))
  }
}

@MainActor func run() async throws {
  var req: SecRequirement?
  var code: SecStaticCode?
  guard SecRequirementCreateWithString(chromeRule as CFString, [], &req) == errSecSuccess,
    SecStaticCodeCreateWithPath(chrome as CFURL, [], &code) == errSecSuccess,
    let code, let req, SecStaticCodeCheckValidity(code, [], req) == errSecSuccess
  else { throw Failure.unavailable }
  let base = try FileManager.default.url(
    for: .applicationSupportDirectory, in: .userDomainMask,
    appropriateFor: nil, create: true
  ).appendingPathComponent(localID)
  try FileManager.default.createDirectory(
    at: base, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
  var info = stat()
  guard lstat(base.path, &info) == 0, info.st_mode & S_IFMT == S_IFDIR,
    info.st_uid == getuid(), info.st_mode & 0o077 == 0
  else { throw Failure.unknown }
  statusFile = base.appendingPathComponent("pilot-status.txt")
  stage(.prompt)
  let profile = base.appendingPathComponent(UUID().uuidString)
  try FileManager.default.createDirectory(
    at: profile, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
  var launched: NSRunningApplication?
  defer {
    // Never terminate a user's existing Chrome process.
    if launched?.isTerminated != false { try? FileManager.default.removeItem(at: profile) }
  }
  let config = NSWorkspace.OpenConfiguration()
  config.createsNewApplicationInstance = true
  config.activates = true
  config.arguments = [
    "--user-data-dir=" + profile.path, "--no-first-run", "--no-default-browser-check",
    "--disable-extensions", "--disable-sync", "--disable-background-networking",
    "--disable-default-apps", "--app=" + ChromeTarget.query,
  ]
  let old = Set(
    NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.Chrome").map(
      \.processIdentifier))
  guard alert("chromeExplain", "chromeSearch") else {
    stage(.cancelled)
    return
  }
  stage(.deviceUnavailable)
  guard NSApp.isActive else { throw Failure.stale }
  let h = Health.probe()
  // This local-only button opens a public URL immediately after a physical
  // confirmation. It cannot grant an unattended lease or inject input.
  guard h.console, h.display,
    NSWorkspace.shared.frontmostApplication?.processIdentifier == getpid(),
    h.sessionLockKnown != true || h.unlocked
  else { throw Failure.stale }
  // Immediate user-initiated launch only. No keyboard, mouse or AX injection.
  stage(.launching)
  let app = try await NSWorkspace.shared.openApplication(at: chrome, configuration: config)
  launched = app
  let pid = app.processIdentifier
  guard !old.contains(pid), app.bundleURL?.standardizedFileURL == chrome.standardizedFileURL,
    signedChrome(pid)
  else { throw Failure.stale }
  defer {
    // Only this freshly created instance belongs to the local acceptance case.
    if !app.isTerminated && signedChrome(pid) { _ = app.terminate() }
    waitForClose(app)
  }
  stage(.attached)
  if !CGPreflightScreenCaptureAccess() {
    stage(.permission)
    if alert("chromePermission", "chromeRequest") { _ = CGRequestScreenCaptureAccess() }
  } else {
    for _ in 0..<24 {
      try await Task.sleep(for: .milliseconds(500))
      if app.isTerminated {
        stage(.closed)
        return
      }
      guard let window = try await selected(app) else { continue }
      let config = SCStreamConfiguration()
      config.width = min(1600, Int(window.frame.width))
      config.height = min(1200, Int(window.frame.height))
      config.capturesAudio = false
      config.showsCursor = false
      stage(.capturing)
      let image = try await SCScreenshotManager.captureImage(
        contentFilter: SCContentFilter(desktopIndependentWindow: window), configuration: config)
      stage(.rechecking)
      guard let again = try await selected(app), again.windowID == window.windowID,
        again.frame == window.frame, again.title == window.title,
        let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
      else { throw Failure.stale }
      let output = base.appendingPathComponent(UUID().uuidString + ".png")
      stage(.saving)
      try png.write(to: output, options: .withoutOverwriting)
      stage(.saved)
      _ = alert("chromeSaved")
      NSWorkspace.shared.activateFileViewerSelecting([output])
      return
    }
    _ = alert("chromeNotVerified")
  }
}

guard designated() else { exit(77) }
let fd = open(
  "/private/tmp/com.enterpriseagent.bridge.console", O_RDWR | O_CREAT | O_NOFOLLOW, 0o600)
guard fd >= 0, flock(fd, LOCK_EX | LOCK_NB) == 0 else { exit(75) }
let app = NSApplication.shared
app.setActivationPolicy(.regular)
Task { @MainActor in
  do { try await run() } catch { _ = alert("chromeNotVerified") }
  NSApp.terminate(nil)
}
app.run()
