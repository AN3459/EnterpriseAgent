import BridgeCore
import Foundation
let health = Health.probe()
print("desktop_v1", health.status, String(decoding:try JSONEncoder().encode(health),as:UTF8.self))
