import UIKit
import WebKit

/// The Google sign-in page in the system web view, with the user agent of that web view.
/// The cookies go from here straight to the core. `finish` gets none of them.
@MainActor
final class YouTubeMusicSignInController: UIViewController, WKUIDelegate {
  enum Outcome {
    case signedIn
    case cancelled
    case failed(String)
  }

  private static let signInURL =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F"
  /// The pages after a sign-in. An account without Premium can land on the second one.
  private static let landings = ["https://music.youtube.com/", "https://www.youtube.com/premium"]
  private static let pollTime: TimeInterval = 1
  /// The last cookie arrives with the page itself.
  private static let landingTime: TimeInterval = 3

  private let finish: (Outcome) -> Void
  private let page: WKWebView
  private let spinner = UIActivityIndicatorView(style: .large)
  private var timer: Timer?
  private var landed: TimeInterval = 0
  private var sending = false
  private var cancelled = false
  private var ended = false

  /// `finish` is called once, after the page closed.
  static func present(from parent: UIViewController, finish: @escaping (Outcome) -> Void) {
    let controller = YouTubeMusicSignInController(finish: finish)
    let root = UINavigationController(rootViewController: controller)
    root.modalPresentationStyle = .fullScreen
    root.overrideUserInterfaceStyle = .dark
    parent.present(root, animated: true)
  }

  private init(finish: @escaping (Outcome) -> Void) {
    // A store in memory: it starts empty and ends with this view.
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    self.finish = finish
    self.page = WKWebView(frame: .zero, configuration: configuration)
    super.init(nibName: nil, bundle: nil)
  }

  required init?(coder: NSCoder) {
    fatalError("this view has no storyboard")
  }

  override func viewDidLoad() {
    super.viewDidLoad()
    // `colors.background` of src/theme.ts.
    view.backgroundColor = UIColor(red: 18 / 255, green: 19 / 255, blue: 27 / 255, alpha: 1)
    page.uiDelegate = self
    page.allowsBackForwardNavigationGestures = true
    page.frame = view.bounds
    page.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    view.addSubview(page)
    spinner.center = CGPoint(x: view.bounds.midX, y: view.bounds.midY)
    spinner.autoresizingMask = [
      .flexibleTopMargin, .flexibleBottomMargin, .flexibleLeftMargin, .flexibleRightMargin,
    ]
    view.addSubview(spinner)
    navigationItem.leftBarButtonItem = UIBarButtonItem(
      systemItem: .cancel,
      primaryAction: UIAction { [weak self] _ in self?.cancel() }
    )
    if let url = URL(string: Self.signInURL) {
      page.load(URLRequest(url: url))
    }
    timer = Timer.scheduledTimer(withTimeInterval: Self.pollTime, repeats: true) { [weak self] _ in
      MainActor.assumeIsolated { self?.look() }
    }
  }

  /// The page does not tell when the sign-in is complete, so the cookies are read on a timer.
  private func look(done: Bool = false) {
    page.configuration.websiteDataStore.httpCookieStore.getAllCookies { [weak self] cookies in
      guard let self, !self.sending, !self.ended else { return }
      let youtube = cookies.filter { cookie in
        [".youtube.com", "youtube.com", "music.youtube.com"].contains(cookie.domain) && cookie.path == "/"
      }
      let names = Set(youtube.map { $0.name })
      let signedIn =
        names.contains("LOGIN_INFO")
        && (names.contains("SAPISID") || names.contains("__Secure-3PAPISID"))
      let url = self.page.url
      self.navigationItem.title = url?.host
      self.showDone(signedIn)
      let onLanding = Self.landings.contains { url?.absoluteString.hasPrefix($0) == true }
      self.landed = signedIn && onLanding ? self.landed + Self.pollTime : 0
      if signedIn && (done || self.landed >= Self.landingTime) {
        self.send(youtube)
      }
    }
  }

  private func showDone(_ shown: Bool) {
    guard shown != (navigationItem.rightBarButtonItem != nil) else { return }
    navigationItem.rightBarButtonItem =
      shown
      ? UIBarButtonItem(
        systemItem: .done,
        primaryAction: UIAction { [weak self] _ in self?.look(done: true) }
      )
      : nil
  }

  private func send(_ cookies: [HTTPCookie]) {
    sending = true
    timer?.invalidate()
    showDone(false)
    page.isHidden = true
    spinner.startAnimating()
    let header = cookies.map { "\($0.name)=\($0.value)" }.joined(separator: "; ")
    page.evaluateJavaScript("navigator.userAgent") { value, _ in
      guard !self.cancelled else { return self.end(.cancelled) }
      let userAgent = value as? String ?? ""
      // An open page would get new cookies, and the server then refuses the ones that the core has.
      self.page.loadHTMLString("", baseURL: nil)
      DispatchQueue.global(qos: .userInitiated).async {
        let error = spotatui_sign_in_youtube_music(header, userAgent)
        let message = error.map { String(cString: $0) }
        spotatui_free(error)
        DispatchQueue.main.async {
          if let message {
            self.end(self.cancelled ? .cancelled : .failed(message))
          } else {
            self.end(.signedIn)
          }
        }
      }
    }
  }

  /// The core answers a cancel at once, and `send` then ends this page with what really happened.
  private func cancel() {
    guard sending else { return end(.cancelled) }
    cancelled = true
    spotatui_cancel_youtube_music_sign_in()
  }

  private func end(_ outcome: Outcome) {
    guard !ended else { return }
    ended = true
    timer?.invalidate()
    page.stopLoading()
    let finish = finish
    presentingViewController?.dismiss(animated: true) { finish(outcome) }
  }

  /// A link that asks for a new window opens in this one.
  func webView(
    _ webView: WKWebView,
    createWebViewWith configuration: WKWebViewConfiguration,
    for navigationAction: WKNavigationAction,
    windowFeatures: WKWindowFeatures
  ) -> WKWebView? {
    webView.load(navigationAction.request)
    return nil
  }
}
