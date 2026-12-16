import BridgeCore
import Darwin
import Foundation
import Security

func signedParent(_ team: String) -> Bool {
  let parent = getppid()
  guard parent > 1, team.range(of: "^[A-Z0-9]{10}$", options: .regularExpression) != nil else {
    return false
  }
  var code: SecCode?
  var req: SecRequirement?
  let attrs = [kSecGuestAttributePid as String: parent] as CFDictionary
  let rule =
    "anchor apple generic and identifier \"com.enterpriseagent.daemon\" and certificate leaf[subject.OU] = \"\(team)\""
  guard SecCodeCopyGuestWithAttributes(nil, attrs, [], &code) == errSecSuccess,
    SecRequirementCreateWithString(rule as CFString, [], &req) == errSecSuccess, let code, let req
  else { return false }
  return SecCodeCheckValidity(code, [], req) == errSecSuccess && getppid() == parent
}

// Only the packaged, separately signed diagnostic client is accepted.
guard let team = Bundle.main.infoDictionary?["EATeam"] as? String else { exit(78) }
let pilot = CommandLine.arguments.dropFirst().elementsEqual(["--pilot"])
var command = Data()
if pilot {
  guard signedParent(team) else { exit(77) }
  while true {
    let chunk = FileHandle.standardInput.readData(ofLength: 4097)
    if chunk.isEmpty { break }
    command.append(chunk)
    guard command.count <= 4096 else { exit(64) }
  }
  guard !command.isEmpty, signedParent(team) else { exit(77) }
}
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
      if pilot {
        guard signedParent(team) else { exit(77) }
        let body = command
        let tag = try local.sign(Data(("desktop_v1/1/pilot/" + body.base64EncodedString()).utf8))
        service.pilotCommand(body, tag: tag) { result in
          guard result.count > 32, result.count < 100000,
            let auth = try? local.sign(body + result.dropFirst(32)),
            auth == result.prefix(32)
          else { exit(77) }
          FileHandle.standardOutput.write(result.dropFirst(32))
          exit(0)
        }
        return
      }
      service.health(try local.sign(Data("desktop_v1/1/health".utf8)), sequence: 1) { data in
        guard let h = try? JSONDecoder().decode(Health.self, from: data) else { exit(78) }
        print("desktop_v1", h.status, String(decoding: data, as: UTF8.self))
        exit(0)
      }
    } catch { exit(77) }
  }
}
dispatchMain()
