import CryptoKit
import Foundation

public enum Failure: Error { case unavailable, stale, unknown }
public final class ConsoleOwner {
  private let lock = NSLock()
  private enum Phase { case paused, ready, active, quarantined }
  private var phase = Phase.paused
  private var monitorLost = false
  private var takeoverMillis: [Int] = []

  // A disabled input monitor requires a new bridge instance. Local return alone
  // must not make a blind controller eligible for a grant.
  func lostMonitor() {
    lock.withLock {
      monitorLost = true
      phase = .quarantined
      until = .now
    }
  }

  func detectedInput(at detection: ContinuousClock.Instant) {
    lock.withLock {
      let active = phase == .active && until > detection
      if phase != .quarantined { phase = .paused }
      until = .now
      if active {
        let elapsed = detection.duration(to: until).components
        let milliseconds = Int(elapsed.seconds * 1000 + (elapsed.attoseconds + 999_999_999_999_999) / 1_000_000_000_000_000)
        if takeoverMillis.count == 512 { takeoverMillis.removeFirst() }
        takeoverMillis.append(max(0,milliseconds))
      }
    }
  }

  public func takeoverSummary() -> (count: Int, p95: Int?) {
    let samples = lock.withLock { takeoverMillis }.sorted()
    let rank = (samples.count * 95 + 99) / 100
    return (samples.count, rank > 0 ? samples[rank-1] : nil)
  }
  private var started = ContinuousClock.now
  public var status: String {
    lock.withLock {
      switch phase {
      case .paused: return "human_owned"
      case .ready: return "unpaired"
      case .quarantined: return "quarantined"
      case .active: return until > .now ? "busy" : "quarantined"
      }
    }
  }
  private var epoch: UInt64 = 0
  private var until: ContinuousClock.Instant = .now
  private var count = 0
  public init() {}
  public func stop() {
    lock.withLock {
      if phase != .quarantined { phase = .paused }
      until = .now
    }
  }
  public func giveBack(clean: Bool) {
    lock.withLock {
      guard !monitorLost, phase != .active else { return }
      phase = clean ? .ready : .quarantined
      until = .now
    }
  }
  public func grant(_ next: UInt64, ms: Int) throws {
    try lock.withLock {
      guard phase == .ready, next > epoch, until <= .now, (1...8000).contains(ms) else {
        throw Failure.stale
      }
      epoch = next
      count = 0
      phase = .active
      started = .now
      until = started + .milliseconds(ms)
    }
  }
  public func finish(_ current: UInt64) throws {
    try lock.withLock {
      guard phase == .active, epoch == current, until > .now else { throw Failure.stale }
      phase = .ready
      until = .now
    }
  }
  public func heartbeat(_ current: UInt64, ms: Int) throws {
    try lock.withLock {
      let now = ContinuousClock.now
      guard phase == .active, current == epoch, until > now, (1...8000).contains(ms) else {
        throw Failure.stale
      }
      until = min(started + .seconds(20), now + .milliseconds(ms))
    }
  }
  public func accept(_ current: UInt64, seq: Int) throws {
    try lock.withLock {
      guard phase == .active, current == epoch, seq == count + 1, seq <= 6, until > .now else {
        throw Failure.stale
      }
      count = seq
    }
  }
  public func permits(_ current: UInt64) -> Bool {
    lock.withLock { phase == .active && current == epoch && until > .now }
  }
}

public final class ReceiptStore {
  private let root: URL
  public init(_ dir: URL) throws {
    root = dir
    try FileManager.default.createDirectory(
      at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    var info = stat()
    guard lstat(dir.path, &info) == 0, info.st_mode & S_IFMT == S_IFDIR,
      info.st_uid == getuid(), info.st_mode & 0o077 == 0 else { throw Failure.unavailable }
  }
  // The bridge holds the machine lock. Serialize the journal check and the
  // action even if two requests arrive concurrently on distinct connections.
  private static let gate = NSLock()
  public enum State: Equatable { case absent, observed, reviewed, unknown }
  public func state(_ effect: UUID) -> State {
    let file = root.appendingPathComponent(effect.uuidString)
    let fd = open(file.path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW)
    guard fd >= 0 else { return errno == ENOENT ? .absent : .unknown }
    defer { close(fd) }
    var info = stat()
    guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
      info.st_nlink == 1, info.st_uid == getuid(), info.st_size > 0, info.st_size <= 128
    else { return .unknown }
    var bytes = [UInt8](repeating: 0, count: Int(info.st_size))
    let length = bytes.count
    guard read(fd, &bytes, length) == length else { return .unknown }
    if bytes == Array("dispatching\nobserved\n".utf8) { return .observed }
    let prefix = Array("dispatching\nreviewed ".utf8)
    guard bytes.count == prefix.count + 65, bytes.starts(with: prefix), bytes.last == 10,
      Self.isDigest(bytes.dropFirst(prefix.count).dropLast()) else { return .unknown }
    return .reviewed
  }
  private static func isDigest<C: Collection>(_ value: C) -> Bool where C.Element == UInt8 {
    value.count == 64 && value.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
  }

  public func unresolved() throws -> [UUID] {
    try FileManager.default.contentsOfDirectory(atPath: root.path).sorted().compactMap { name in
      guard let id = UUID(uuidString: name), id.uuidString == name else { throw Failure.unknown }
      return state(id) == .unknown ? id : nil
    }
  }

  /// Append a local review without ever turning uncertainty into a delivery receipt.
  /// The writer holds an exclusive file lock for the entire operation, including awaits.
  public func review(_ effect: UUID, proof: String) throws {
    guard Self.isDigest(proof.utf8), Self.gate.try() else { throw Failure.unavailable }
    defer { Self.gate.unlock() }
    let fd = open(root.appendingPathComponent(effect.uuidString).path,
                  O_RDWR | O_APPEND | O_NOFOLLOW | O_NONBLOCK)
    guard fd >= 0 else { throw Failure.unknown }
    defer { close(fd) }
    var info = stat()
    var bytes = [UInt8](repeating: 0, count: 12)
    guard flock(fd, LOCK_EX | LOCK_NB) == 0, fstat(fd, &info) == 0,
      info.st_mode & S_IFMT == S_IFREG, info.st_nlink == 1, info.st_uid == getuid(),
      info.st_size == 12, read(fd, &bytes, 12) == 12, bytes == Array("dispatching\n".utf8)
    else { throw Failure.unknown }
    let record = "reviewed " + proof + "\n"
    guard write(fd, record, record.utf8.count) == record.utf8.count, fsync(fd) == 0,
      state(effect) == .reviewed else { throw Failure.unknown }
  }
  public func ready() throws -> Bool {
    let names = try FileManager.default.contentsOfDirectory(atPath: root.path)
    return names.allSatisfy { name in
      guard let id = UUID(uuidString: name), name == id.uuidString else { return false }
      let status = state(id)
      return status == .observed || status == .reviewed
    }
  }
  private func begin(_ effect: UUID) throws -> Int32 {
    guard Self.gate.try() else { throw Failure.unavailable }
    defer { Self.gate.unlock() }
    guard try ready() else { throw Failure.unknown }
    let file = root.appendingPathComponent(effect.uuidString)
    let fd = open(file.path, O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW, 0o600)
    guard fd >= 0 else { throw Failure.unknown }
    var committed = false
    defer { if !committed { close(fd) } }
    let directory = open(root.path, O_RDONLY | O_DIRECTORY)
    guard directory >= 0 else { throw Failure.unknown }
    defer { close(directory) }
    guard flock(fd, LOCK_EX | LOCK_NB) == 0, write(fd, "dispatching\n", 12) == 12, fsync(fd) == 0, fsync(directory) == 0 else {
      throw Failure.unknown
    }
    committed = true
    return fd
  }
  private func finish(_ fd: Int32) throws {
    guard write(fd, "observed\n", 9) == 9, fsync(fd) == 0
    else { throw Failure.unknown }
  }

  public func perform(_ effect: UUID, work: () -> Bool) throws {
    let fd = try begin(effect)
    defer { close(fd) }
    guard work() else { throw Failure.unknown }
    try finish(fd)
  }
  @MainActor public func performProbe(_ effect: UUID, work: () async throws -> Void) async throws {
    let fd = try begin(effect)
    defer { close(fd) }
    do { try await work() } catch { throw Failure.unknown }
    try finish(fd)
  }
}
