import AVFoundation
import ExpoModulesCore

/// The page storage, kept as long as the core: a JavaScript reload must not lose the session token.
private enum SessionStorage {
  static let lock = NSLock()
  static var items: [String: String] = [:]
}

private let coreQueue = DispatchQueue(label: "spotatui.start", qos: .userInitiated)

public class SpotatuiCoreSubscriber: ExpoAppDelegateSubscriber {
  public func appDelegateWillBeginInitialization() {
    // The module call reuses the running core and reports any startup failure.
    coreQueue.async { _ = try? startCore() }
  }
}

public class SpotatuiCoreModule: Module {
  public func definition() -> ModuleDefinition {
    Name("SpotatuiCore")

    // The start blocks until the core serves, so it leaves the queue all modules share.
    AsyncFunction("start") { () throws -> String in
      try startCore()
    }.runOnQueue(coreQueue)

    Function("getItem") { (key: String) -> String? in
      SessionStorage.lock.withLock { SessionStorage.items[key] }
    }

    Function("setItem") { (key: String, value: String) in
      SessionStorage.lock.withLock { SessionStorage.items[key] = value }
    }

    AsyncFunction("signInToYouTubeMusic") { (promise: Promise) in
      guard let parent = self.appContext?.utilities?.currentViewController() else {
        promise.reject("ERR_SIGN_IN", "no screen is open")
        return
      }
      MainActor.assumeIsolated {
        YouTubeMusicSignInController.present(from: parent) { outcome in
          switch outcome {
          case .signedIn: promise.resolve(true)
          case .cancelled: promise.resolve(false)
          case .failed(let message): promise.reject("ERR_SIGN_IN", message)
          }
        }
      }
    }.runOnQueue(.main)
  }
}

/// Starts the core in the app's own folders and returns its launch URL; the symbols are in mobile/core/src/ios.rs.
private func startCore() throws -> String {
  let session = AVAudioSession.sharedInstance()
  do {
    try session.setCategory(.playback)
    try session.setActive(true)
  } catch {
    NSLog("spotatui: audio session: \(error)")
  }
  let manager = FileManager.default
  let files = manager.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].path
  let cache = manager.urls(for: .cachesDirectory, in: .userDomainMask)[0].path
  try manager.createDirectory(atPath: files, withIntermediateDirectories: true)
  var error: UnsafeMutablePointer<CChar>?
  guard let url = spotatui_start(files, cache, &error) else {
    let text = error.map { String(cString: $0) } ?? "the core returned no URL"
    spotatui_free(error)
    throw Exception(name: "CoreStartError", description: text)
  }
  defer { spotatui_free(url) }
  return String(cString: url)
}
