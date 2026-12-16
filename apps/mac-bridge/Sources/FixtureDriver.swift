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
      let children = attr(windows[0], kAXChildrenAttribute) as? [AXUIElement], children.count == 1,
      attr(children[0], kAXRoleAttribute) as? String == kAXTextFieldRole,
      attr(children[0], kAXIdentifierAttribute) as? String == "ea.title",
      attr(children[0], kAXSubroleAttribute) as? String != kAXSecureTextFieldSubrole
    else { throw Failure.stale }
    return children[0]
  }
  public func reversibleCheck() throws {
    let node = try field()
    guard attr(node, kAXValueAttribute) as? String == "fixture" else { throw Failure.stale }
    for value in ["verified", "fixture"] {
      guard CFEqual(try field(), node), owner.permits(epoch),
        AXUIElementSetAttributeValue(node, kAXValueAttribute as CFString, value as CFString)
          == .success,
        attr(try field(), kAXValueAttribute) as? String == value
      else { throw Failure.unknown }
    }
  }
  public func windowDigest() async throws -> Int {
    _ = try field()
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
    let frame = try await SCScreenshotManager.captureImage(
      contentFilter: SCContentFilter(desktopIndependentWindow: windows[0]), configuration: config)
    _ = try field()
    return frame.width
  }
}
