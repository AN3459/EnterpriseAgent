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
window.center()
window.makeKeyAndOrderFront(nil)
app.run()
