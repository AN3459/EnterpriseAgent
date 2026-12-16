import AppKit

public final class Monitor {
  let owner: ConsoleOwner
  private var token: Any?
  private var observers = [NSObjectProtocol]()
  public init(_ owner: ConsoleOwner) { self.owner = owner }
  public func start() throws {
    guard CGPreflightListenEventAccess() else { throw Failure.unavailable }
    token = NSEvent.addGlobalMonitorForEvents(matching: [
      .keyDown, .flagsChanged, .mouseMoved, .scrollWheel, .leftMouseDown, .rightMouseDown,
      .leftMouseDragged, .otherMouseDown,
    ]) { [owner] event in
      if let e = event.cgEvent,
        FixtureDriver.isProbeEvent(
          source: e.getIntegerValueField(.eventSourceUnixProcessID),
          marker: e.getIntegerValueField(.eventSourceUserData))
      {
        return
      }
      owner.stop()
    }
    guard token != nil else { throw Failure.unavailable }
    for event in [
      NSWorkspace.willSleepNotification, NSWorkspace.sessionDidResignActiveNotification,
      NSWorkspace.didWakeNotification,
    ] {
      observers.append(
        NSWorkspace.shared.notificationCenter.addObserver(forName: event, object: nil, queue: nil) {
          [owner] _ in owner.stop()
        })
    }
    observers.append(
      NotificationCenter.default.addObserver(
        forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: nil
      ) { [owner] _ in owner.stop() })
  }
}
