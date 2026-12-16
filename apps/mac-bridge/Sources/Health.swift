import AppKit
import ApplicationServices

public struct Health: Codable {
  public let console, unlocked, display, ax, capture, listen, post: Bool
  public struct Display: Codable {
    let x, y, width, height, scale: Double
  }
  public var screens: [Display]? = nil
  public var sessionLockKnown: Bool? = nil
  public var localOwner: String? = nil
  public var protocolVersion: String? = "desktop_v1"
  public var recovery: String? = nil
  public var status: String {
    if !console { return "no_console" }
    if !unlocked { return "locked_or_unknown" }
    if !display { return "no_display" }
    if !(ax && listen && post) { return "permission_missing" }
    return "unpaired"
  }
  public static func probe() -> Health {
    let info = CGSessionCopyCurrentDictionary() as? [String: Any]
    let active =
      info?["kCGSSessionOnConsoleKey"] as? Bool == true
      && info?["kCGSSessionUserIDKey"] as? Int == Int(getuid())
    var h = Health(
      console: active, unlocked: info?["CGSSessionScreenIsLocked"] as? Bool == false,
      display: !NSScreen.screens.isEmpty, ax: AXIsProcessTrusted(),
      capture: CGPreflightScreenCaptureAccess(), listen: CGPreflightListenEventAccess(),
      post: CGPreflightPostEventAccess())
    h.sessionLockKnown = info?["CGSSessionScreenIsLocked"] as? Bool != nil
    h.screens = NSScreen.screens.compactMap { screen in
      guard let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber
      else { return nil }
      let frame = CGDisplayBounds(id.uint32Value)
      return Display(
        x: frame.origin.x, y: frame.origin.y, width: frame.width, height: frame.height,
        scale: screen.backingScaleFactor)
    }
    if h.screens?.count != NSScreen.screens.count {
      h = Health(
        console: h.console, unlocked: h.unlocked, display: false, ax: h.ax, capture: h.capture,
        listen: h.listen, post: h.post)
    }
    switch h.status {
    case "no_console": h.recovery = "local_login_required"
    case "locked_or_unknown": h.recovery = "confirm_unlocked_session"
    case "no_display": h.recovery = "check_display_topology"
    case "permission_missing": h.recovery = "review_signed_component_permissions"
    default: h.recovery = "registration_required"
    }
    return h
  }
}
