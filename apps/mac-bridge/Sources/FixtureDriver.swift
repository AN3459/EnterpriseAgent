import AppKit
import ScreenCaptureKit
import Security

// The fixture is the only native adapter admitted by this build.
public struct FixtureDriver {
  let app: NSRunningApplication
  let owner: ConsoleOwner
  let epoch: UInt64
  public init(owner: ConsoleOwner, epoch: UInt64, team: String) throws {
    let matches = NSRunningApplication.runningApplications(
      withBundleIdentifier: "com.enterpriseagent.fixture")
    guard matches.count == 1, let candidate = matches.first, candidate.isActive,
      team.range(of: "^[A-Z0-9]{10}$", options: .regularExpression) != nil
    else { throw Failure.unavailable }
    var code: SecCode?
    var req: SecRequirement?
    let attrs = [kSecGuestAttributePid as String: candidate.processIdentifier] as CFDictionary
    let rule =
      "anchor apple generic and identifier \"com.enterpriseagent.fixture\" and certificate leaf[subject.OU] = \"\(team)\""
    guard SecCodeCopyGuestWithAttributes(nil, attrs, [], &code) == errSecSuccess,
      SecRequirementCreateWithString(rule as CFString, [], &req) == errSecSuccess,
      SecCodeCheckValidity(code!, [], req) == errSecSuccess
    else { throw Failure.unavailable }
    self.app = candidate
    self.owner = owner
    self.epoch = epoch
  }
  func attr(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(node, key as CFString, &value) == .success else {
      return nil
    }
    return value
  }
  func field() throws -> AXUIElement {
    let h = Health.probe()
    guard owner.permits(epoch), app.isActive, !app.isTerminated, h.status == "unpaired" else {
      throw Failure.stale
    }
    let root = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(root, 0.2)
    guard let windows = attr(root, kAXWindowsAttribute) as? [AXUIElement], windows.count == 1,
      attr(windows[0], kAXTitleAttribute) as? String == "EA Fixture",
      let elements = attr(windows[0], kAXChildrenAttribute) as? [AXUIElement]
    else { throw Failure.stale }
    // Window controls also occur in AXChildren on a titled window.
    let children = elements.filter { attr($0, kAXIdentifierAttribute) as? String == "ea.title" }
    guard children.count == 1,
      attr(children[0], kAXRoleAttribute) as? String == kAXTextFieldRole,
      attr(children[0], kAXIdentifierAttribute) as? String == "ea.title",
      attr(children[0], kAXSubroleAttribute) as? String != kAXSecureTextFieldSubrole
    else { throw Failure.stale }
    return children[0]
  }
  public func reversibleCheck() throws {
    let node = try field()
    let baseline = try geometry(node)
    guard attr(node, kAXValueAttribute) as? String == "fixture" else { throw Failure.stale }
    for value in ["verified", "fixture"] {
      try checkTarget(node, baseline)
      guard CFEqual(try field(), node), owner.permits(epoch),
        AXUIElementSetAttributeValue(node, kAXValueAttribute as CFString, value as CFString)
          == .success,
        attr(try field(), kAXValueAttribute) as? String == value
      else { throw Failure.unknown }
    }
  }
  @MainActor public func checkWindowCapture() async throws {
    let original = try field()
    let baseline = try geometry(original)
    try checkTarget(original, baseline)
    guard attr(original, kAXValueAttribute) as? String == "fixture" else { throw Failure.stale }
    guard CGPreflightScreenCaptureAccess() else { throw Failure.unavailable }
    let content = try await SCShareableContent.excludingDesktopWindows(
      true, onScreenWindowsOnly: true)
    let windows = content.windows.filter {
      $0.owningApplication?.processID == app.processIdentifier && $0.windowLayer == 0
    }
    guard windows.count == 1, windows[0].title == "EA Fixture", owner.permits(epoch) else {
      throw Failure.stale
    }
    let config = SCStreamConfiguration()
    config.capturesAudio = false
    config.width = 360
    config.height = 110
    guard CFEqual(original, try field()), owner.permits(epoch) else { throw Failure.stale }
    try checkTarget(original, baseline)
    let frame = try await SCScreenshotManager.captureImage(
      contentFilter: SCContentFilter(desktopIndependentWindow: windows[0]), configuration: config)
    try checkTarget(original, baseline)
    guard CFEqual(original, try field()), owner.permits(epoch),
      attr(original, kAXValueAttribute) as? String == "fixture",
      frame.width == 360, frame.height == 110, frame.dataProvider != nil
    else { throw Failure.stale }
    // No image or persistent fingerprint leaves this local preflight.
  }
}

extension FixtureDriver {
  static let marker = Int64.random(in: 1...Int64.max)
  static func isProbeEvent(source: Int64, marker: Int64) -> Bool {
    source == Int64(getpid()) && marker == Self.marker
  }

  // No caller-supplied key, coordinate, process or event. The separately
  // signed fixture consumes the pairs locally and reports each completed pair.
  @MainActor public func inputCheck() async throws {
    guard Bundle.main.bundleIdentifier == "com.enterpriseagent.bridge",
      Bundle.main.infoDictionary?["EAFixturePilot"] as? Bool == true
    else { throw Failure.unavailable }
    let node = try field()
    let baseline = try geometry(node)
    func check(_ expected: String) throws {
      try checkTarget(node, baseline)
      guard CFEqual(try field(), node),
        attr(node, kAXValueAttribute) as? String == expected,
        CGEventSource.flagsState(.combinedSessionState).intersection(
          [.maskShift, .maskControl, .maskAlternate, .maskCommand, .maskSecondaryFn]).isEmpty,
        owner.permits(epoch)
      else { throw Failure.stale }
    }
    try check("fixture")
    let center = try baseline.target()
    guard let source = CGEventSource(stateID: .privateState),
      let click = CGEvent(
        mouseEventSource: source, mouseType: .leftMouseDown,
        mouseCursorPosition: center, mouseButton: .left),
      let release = CGEvent(
        mouseEventSource: source, mouseType: .leftMouseUp,
        mouseCursorPosition: center, mouseButton: .left),
      let press = CGEvent(keyboardEventSource: source, virtualKey: 7, keyDown: true),
      let lift = CGEvent(keyboardEventSource: source, virtualKey: 7, keyDown: false)
    else { throw Failure.unavailable }
    func pair(_ down: CGEvent, _ up: CGEvent, before: String, after: String) async throws {
      for e in [down, up] {
        e.flags = []
        e.setIntegerValueField(.eventSourceUserData, value: Self.marker)
      }
      try check(before)
      let pid = app.processIdentifier
      down.postToPid(pid)
      up.postToPid(pid)
      try await Task.sleep(for: .milliseconds(150))
      try check(after)
    }
    try await pair(click, release, before: "fixture", after: "clicked")
    try await pair(press, lift, before: "clicked", after: "confirmed")
    guard owner.permits(epoch),
      AXUIElementSetAttributeValue(node, kAXValueAttribute as CFString, "fixture" as CFString)
        == .success
    else { throw Failure.unknown }
    try check("fixture")
  }
}
