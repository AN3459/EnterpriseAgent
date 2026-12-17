import XCTest

@testable import BridgeCore

final class ChromeTargetTests: XCTestCase {
  func testDedicatedSearchWindow() {
    XCTAssertEqual(ChromeTarget.query, "https://www.google.com/search?q=OpenAI")
    for title in ["OpenAI - Google Search", "openai - Google 搜索", "OpenAI - Google 検索"] {
      XCTAssertTrue(
        ChromeTarget.accepts(
          expected: 7, actual: 7, windows: 1,
          title: title, active: true, visible: true))
    }
  }

  func testNeverFallsBackToAnotherWindow() {
    for (pid, count, title, active, visible) in [
      (6, 1, "OpenAI - Google Search", true, true),
      (7, 2, "OpenAI - Google Search", true, true),
      (7, 1, "Google Accounts", true, true),
      (7, 1, "OpenAI - Google Search", false, true),
      (7, 1, "OpenAI - Google Search", true, false),
    ] {
      XCTAssertFalse(
        ChromeTarget.accepts(
          expected: 7, actual: Int32(pid), windows: count,
          title: title, active: active, visible: visible))
    }
  }
}
