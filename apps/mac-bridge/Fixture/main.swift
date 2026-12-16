import AppKit

guard CommandLine.arguments.contains("--designated-test") else { exit(64) }
let app = NSApplication.shared
let window = NSWindow(
  contentRect: NSRect(x: 0, y: 0, width: 360, height: 110), styleMask: [.titled, .closable],
  backing: .buffered, defer: false)
window.title = "EA Fixture"
let field = NSTextField(string: "fixture")
field.setAccessibilityIdentifier("ea.title")
field.frame = NSRect(x: 20, y: 48, width: 320, height: 30)
window.contentView!.addSubview(field)
if CommandLine.arguments.contains("--self-test") {
  let old = field.stringValue
  field.stringValue = "test"
  guard field.stringValue == "test" else { exit(1) }
  field.stringValue = old
  exit(field.stringValue == old ? 0 : 1)
}
// Test window only. Consume the marked pairs without inserting user text
// or persisting any event data. No observer outside our application.
var probeMarker: Int64?
var expected = NSEvent.EventType.leftMouseDown
let probe = NSEvent.addLocalMonitorForEvents(matching: [
  .leftMouseDown, .leftMouseUp, .keyDown, .keyUp,
]) { event in
  guard let cg = event.cgEvent, event.window === window else { return event }
  let value = cg.getIntegerValueField(.eventSourceUserData)
  guard value != 0 else { return event }
  if event.type == .leftMouseDown && field.stringValue == "fixture"
    && field.frame.contains(event.locationInWindow)
  {
    probeMarker = value
    expected = .leftMouseUp
    return nil
  }
  guard probeMarker == value, event.type == expected else { return event }
  switch event.type {
  case .leftMouseUp:
    guard field.frame.contains(event.locationInWindow) else { return nil }
    field.stringValue = "clicked"
    expected = .keyDown
  case .keyDown:
    expected = .keyUp
  case .keyUp:
    field.stringValue = "confirmed"
    probeMarker = nil
    expected = .leftMouseDown
  default: break
  }
  return nil
}
guard probe != nil else { exit(78) }
window.center()
window.makeKeyAndOrderFront(nil)
app.run()
