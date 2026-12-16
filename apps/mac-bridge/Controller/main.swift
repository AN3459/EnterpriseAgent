import BridgeCore
import Darwin
import Foundation

// Only the packaged, separately signed diagnostic client is accepted.
guard let team = Bundle.main.infoDictionary?["EATeam"] as? String else { exit(78) }
let client = try TrustedConnection.client(team)
let local = Challenge()
guard let service = client.remoteObjectProxyWithErrorHandler({ _ in exit(77) }) as? BridgeControl
else { exit(77) }
DispatchQueue.global().asyncAfter(deadline: .now() + 5) { exit(75) }
if CommandLine.arguments.contains("--pause") {
  service.pause { ok in exit(ok ? 0 : 1) }
} else {
  service.challenge(local.offer) { response in
    do {
      guard response.count == 100 else { throw Failure.unavailable }
      let peer = response.prefix(68)
      try local.pair(with: peer)
      guard response.suffix(32) == (try local.sign(local.offer + peer)) else { throw Failure.stale }
      service.health(try local.sign(Data("desktop_v1/1/health".utf8)), sequence: 1) { data in
        guard let h = try? JSONDecoder().decode(Health.self, from: data) else { exit(78) }
        print("desktop_v1", h.status, String(decoding: data, as: UTF8.self))
        exit(0)
      }
    } catch { exit(77) }
  }
}
dispatchMain()
