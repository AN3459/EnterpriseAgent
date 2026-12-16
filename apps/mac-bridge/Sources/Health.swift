import AppKit
import ApplicationServices

public struct Health: Codable {
    public let console, unlocked, display, ax, capture, listen, post: Bool
    public var status: String {
        if !console { return "no_console" }
        if !unlocked { return "locked_or_unknown" }
        if !display { return "no_display" }
        if !(ax && listen && post) { return "permission_missing" }
        return "unpaired"
    }
    public static func probe() -> Health {
        let info = CGSessionCopyCurrentDictionary() as? [String:Any]
        let active = info?["kCGSSessionOnConsoleKey"] as? Bool == true &&
            info?["kCGSSessionUserIDKey"] as? Int == Int(getuid())
        return Health(console:active, unlocked:info?["CGSSessionScreenIsLocked"] as? Bool == false,
            display:!NSScreen.screens.isEmpty, ax:AXIsProcessTrusted(),
            capture:CGPreflightScreenCaptureAccess(), listen:CGPreflightListenEventAccess(),
            post:CGPreflightPostEventAccess())
    }
}
