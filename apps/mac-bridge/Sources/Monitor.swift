import AppKit

public final class Monitor {
  let owner: ConsoleOwner
  private var token: CFMachPort?
  private var observers = [NSObjectProtocol]()
  public init(_ owner: ConsoleOwner) { self.owner = owner }
  public func start() throws {
    guard CGPreflightListenEventAccess() else { throw Failure.unavailable }
    // Listen only on the designated fixture build. The event callback never
    // inspects key codes, text or coordinates and runs outside AppKit's AX loop.
    guard Bundle.main.infoDictionary?["EAFixturePilot"] as? Bool == true,
          token == nil else { throw Failure.unavailable }
    let events: [CGEventType] = [
      .keyDown, .flagsChanged, .mouseMoved, .scrollWheel, .leftMouseDown,
      .rightMouseDown, .leftMouseDragged, .rightMouseDragged, .otherMouseDown, .otherMouseDragged,
    ]
    let mask = events.reduce(CGEventMask(0)) { $0 | (CGEventMask(1) << $1.rawValue) }
    let ready = DispatchSemaphore(value: 0)
    // The control listener and its owner live for the full bridge process.
    Thread.detachNewThread { [self] in
      Thread.current.name = "EA local takeover"
      Thread.current.qualityOfService = .userInteractive
      guard let tap = CGEvent.tapCreate(
        tap: .cgSessionEventTap, place: .headInsertEventTap, options: .listenOnly,
        eventsOfInterest: mask, callback: { _, kind, event, context in
          let detected = ContinuousClock.now
          guard let context else { return Unmanaged.passUnretained(event) }
          let owner = Unmanaged<ConsoleOwner>.fromOpaque(context).takeUnretainedValue()
          if kind == .tapDisabledByTimeout || kind == .tapDisabledByUserInput {
            owner.lostMonitor()
          } else if !FixtureDriver.isProbeEvent(
            source: event.getIntegerValueField(.eventSourceUnixProcessID),
            marker: event.getIntegerValueField(.eventSourceUserData)) {
            owner.detectedInput(at: detected)
          }
          return Unmanaged.passUnretained(event)
        }, userInfo: Unmanaged.passUnretained(owner).toOpaque()),
        let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
      else {
        owner.lostMonitor()
        ready.signal()
        return
      }
      CFRunLoopAddSource(CFRunLoopGetCurrent(), source, .defaultMode)
      CGEvent.tapEnable(tap: tap, enable: true)
      guard CGEvent.tapIsEnabled(tap: tap) else {
        owner.lostMonitor()
        ready.signal()
        return
      }
      token = tap
      ready.signal()
      CFRunLoopRun()
      owner.lostMonitor()
    }
    guard ready.wait(timeout: .now() + 2) == .success, token != nil else {
      owner.lostMonitor()
      throw Failure.unavailable
    }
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
