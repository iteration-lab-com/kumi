// `mode = "choose"`: the person using the app picks the server. This part is the same on macOS
// and iOS.

/// What a server address may be: `https://host[:port]`, or plain http to this machine.
enum ServerOrigin {
    private static func all(_ text: Substring, in allowed: String) -> Bool {
        !text.isEmpty && text.allSatisfy { allowed.contains($0) }
    }

    /// `text` as `scheme://host[:port]` in lower case, when the app may use it.
    static func clean(_ text: String) -> String? {
        let lower = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard let mark = lower.range(of: "://") else { return nil }
        let scheme = String(lower[..<mark.lowerBound])
        var authority = lower[mark.upperBound...]
        if authority.hasSuffix("/") {
            authority = authority.dropLast()
        }
        var host = authority
        var port: Substring?
        if authority.hasPrefix("[") {
            guard let end = authority.firstIndex(of: "]") else { return nil }
            host = authority[...end]
            guard all(host.dropFirst().dropLast(), in: "0123456789abcdef:.") else { return nil }
            let after = authority[authority.index(after: end)...]
            if !after.isEmpty {
                guard after.hasPrefix(":") else { return nil }
                port = after.dropFirst()
            }
        } else {
            if let colon = authority.firstIndex(of: ":") {
                host = authority[..<colon]
                port = authority[authority.index(after: colon)...]
            }
            guard all(host, in: "abcdefghijklmnopqrstuvwxyz0123456789.-_"), !host.hasPrefix("."), !host.hasPrefix("-") else { return nil }
        }
        let here = host == "127.0.0.1" || host == "localhost" || host == "[::1]"
        guard scheme == "https" || (scheme == "http" && here) else { return nil }
        guard let port else { return "\(scheme)://\(host)" }
        guard all(port, in: "0123456789"), let number = Int(port), number > 0, number <= 65535 else { return nil }
        return number == (scheme == "https" ? 443 : 80) ? "\(scheme)://\(host)" : "\(scheme)://\(host):\(number)"
    }

    /// A link `<scheme>://join?server=…`. `address` is nil when the one it names cannot be used.
    static func join(_ link: URL, scheme: String?) -> (isJoin: Bool, address: String?) {
        guard let scheme, link.scheme?.lowercased() == scheme.lowercased(),
              let parts = URLComponents(url: link, resolvingAgainstBaseURL: false) else { return (false, nil) }
        let path = ((parts.host ?? "") + parts.path).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard path.lowercased() == "join" else { return (false, nil) }
        return (true, (parts.queryItems ?? []).first { $0.name == "server" }?.value.flatMap(clean))
    }
}

/// The server this app talks to, kept from launch to launch until another one is picked.
enum ServerChoice {
    // Not under the names `kumiNative.storage` writes: no page can set it.
    private static let name = "KumiServerURL"

    static var saved: String? {
        UserDefaults.standard.string(forKey: name).flatMap(ServerOrigin.clean)
    }

    static func save(_ origin: String) {
        UserDefaults.standard.set(origin, forKey: name)
    }

    /// The name a page's value is kept under in `kumiNative.storage`: no server reads what
    /// another one kept. The page is known by where it came from, not by the server in use: one
    /// of the last server may still be there while the next is loading.
    @MainActor
    static func storageKey(_ key: String, _ page: WKSecurityOrigin) -> String {
        "@\(page.protocol)://\(page.host):\(page.port)|\(key)"
    }

    static func linkNote(_ origin: String) -> String {
        "A link asks to connect to \(origin). Connect only if you know who runs that server: it will see what you type there."
    }

    static let badLinkNote = "The link you opened holds an address that cannot be used."
}

/// Follows no redirect: the address that answers is the one that was typed.
private final class NoRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

/// The page that asks for a server, in a web view of its own: nothing but this page is ever
/// shown in it, and no page of a server can speak on its channel.
@MainActor
final class ServerPicker: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
    let view: WKWebView
    private let finished: (String?) -> Void

    /// `value` fills the address in. `auto` checks it at once. `finished` gets the server that
    /// was picked, or nil when the person went back.
    init(value: String, note: String, cancel: Bool, auto: Bool, finished: @escaping (String?) -> Void) {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        view = WKWebView(frame: .zero, configuration: config)
        self.finished = finished
        super.init()
        config.userContentController.add(self, name: "kumiPicker")
        view.navigationDelegate = self
        var settings: [String: Any] = [
            "id": AppConfig.id, "name": AppConfig.name, "appearance": AppConfig.appearance,
            "value": value, "note": note, "cancel": cancel, "auto": auto,
        ]
        if let accent = AppConfig.accentHex {
            settings["accent"] = accent
        }
        let json = Self.json(settings).replacingOccurrences(of: "<", with: "\\u003c")
        view.loadHTMLString(Self.page.replacingOccurrences(of: "__KUMI_PICKER__", with: json), baseURL: nil)
    }

    /// The web view holds on to whoever listens to it: let go when the page is done.
    func dismiss() {
        view.configuration.userContentController.removeScriptMessageHandler(forName: "kumiPicker")
        view.removeFromSuperview()
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let body = message.body as? [String: Any], let op = body["op"] as? String else { return }
        let arg = body["arg"] as? String ?? ""
        switch op {
        case "probe":
            probe(arg)
        case "set":
            guard let origin = ServerOrigin.clean(arg) else {
                view.evaluateJavaScript("window.__kumiPicker.failed('That address cannot be used.')", completionHandler: nil)
                return
            }
            finished(origin)
        case "cancel":
            finished(nil)
        default:
            break
        }
    }

    /// `GET <origin>/_kumi/app-info`. The page reads the answer; status 0 is no answer.
    private func probe(_ asked: String) {
        guard let origin = ServerOrigin.clean(asked), let url = URL(string: origin + "/_kumi/app-info") else {
            answer(asked, 0, "")
            return
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 10)
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let session = URLSession(configuration: .ephemeral, delegate: NoRedirects(), delegateQueue: nil)
        session.dataTask(with: request) { data, response, _ in
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            let body = String(decoding: (data ?? Data()).prefix(65536), as: UTF8.self)
            Task { @MainActor in self.answer(asked, status, body) }
        }.resume()
        session.finishTasksAndInvalidate()
    }

    private func answer(_ origin: String, _ status: Int, _ body: String) {
        view.evaluateJavaScript("window.__kumiPicker.probed(\(Self.json(origin)), \(status), \(Self.json(body)))", completionHandler: nil)
    }

    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        decisionHandler(navigationAction.request.url?.scheme == "about" ? .allow : .cancel)
    }

    private static func json(_ value: Any) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed]) else { return "null" }
        return String(decoding: data, as: UTF8.self)
    }

    private static let page = #"""
{{PICKER_HTML}}
"""#
}
