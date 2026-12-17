import Foundation

/// Fixed, local-only acceptance case. No model text, path or URL is accepted.
public enum ChromeTarget {
  public static let query = "https://www.google.com/search?q=OpenAI"
  public static func accepts(
    expected: Int32, actual: Int32?, windows: Int, title: String?,
    active: Bool, visible: Bool
  ) -> Bool {
    guard active, visible, windows == 1, expected > 0, actual == expected,
      let title, title.count < 160
    else { return false }
    let lower = title.lowercased()
    return lower.hasPrefix("openai - google") && !lower.contains("sign in")
  }
}
