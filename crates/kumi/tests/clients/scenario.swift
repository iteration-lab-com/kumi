// The proof for the Swift client: a command-line program run against a served examples/invoicing.
//   swiftc -parse-as-library Client.swift scenario.swift -o scenario && ./scenario <the address the server printed>
import Foundation

func check(_ what: String, _ ok: Bool, _ got: Any? = nil) {
    if !ok {
        print("FAILED: \(what)" + (got.map { " · got \($0)" } ?? ""))
        exit(1)
    }
    print("ok: \(what)")
}

/// Every error of a script is a case; a switch that forgets one does not compile.
func describe(_ e: InvoicesAddLineError) -> String {
    switch e {
    case .notFound: return "no such invoice"
    case .notADraft: return "not a draft"
    case .totalTooLarge: return "too large"
    case .invalid: return "invalid input"
    case .unauthorized: return "sign in"
    case .forbidden: return "not allowed"
    case .badRequest: return "unreadable"
    case .unexpected: return "unexpected"
    }
}

/// What a subscription delivered, collected for the checks.
actor Seen {
    var all: [Result<InvoicesShowOutput, InvoicesShowError>] = []
    func add(_ r: Result<InvoicesShowOutput, InvoicesShowError>) {
        all.append(r)
    }
    func count() -> Int {
        all.count
    }
    func at(_ i: Int) -> Result<InvoicesShowOutput, InvoicesShowError>? {
        i < all.count ? all[i] : nil
    }
}

final class Sessions: @unchecked Sendable {
    private let lock = NSLock()
    private var list: [String?] = []
    func add(_ s: String?) {
        lock.lock()
        list.append(s)
        lock.unlock()
    }
    var all: [String?] {
        lock.lock()
        defer { lock.unlock() }
        return list
    }
}

func until(_ what: String, _ test: () async -> Bool) async {
    for _ in 0..<100 {
        if await test() {
            break
        }
        try? await Task.sleep(nanoseconds: 50_000_000)
    }
    check(what, await test())
}

@main
struct Scenario {
    static func main() async {
        guard CommandLine.arguments.count > 1 else { fatalError("usage: scenario <the address the server printed, as http://host:port>") }
        let base = CommandLine.arguments[1]
        let sessions = Sessions()
        let client = KumiClient(baseURL: base, onSession: { sessions.add($0) })

        // Nobody is signed in: a built-in error, as a typed value.
        do {
            let page = try await client.invoicesList()
            check("signed out, a page answers the typed error `unauthorized`", false, page)
        } catch {
            // `error` is InvoicesListError here, not `any Error`: the function throws nothing else.
            let e: InvoicesListError = error
            if case .unauthorized(let f) = e {
                check("signed out, a page answers the typed error `unauthorized`", f.status == 401, f)
            } else {
                check("signed out, a page answers the typed error `unauthorized`", false, e)
            }
        }

        // A script with a `limit`: a call over it is the named error `rateLimited`, and until then
        // each call got as far as the input rules (the limit counts calls, whatever comes of them).
        var sawLimit = false
        var onlyInvalidBefore = true
        var signups = 0
        while signups < 25 && !sawLimit && onlyInvalidBefore {
            signups += 1
            do {
                _ = try await client.authSignup(AuthSignupInput(email: "x@example.com", name: "X", password: "short"))
                onlyInvalidBefore = false
            } catch {
                if case .rateLimited(let failure) = error {
                    sawLimit = failure.status == 429 && failure.message == "Too many requests. Try again in a moment."
                    onlyInvalidBefore = sawLimit
                } else if case .invalid = error {
                    continue
                } else {
                    onlyInvalidBefore = false
                }
            }
        }
        check("over a script's limit the call is the named error `rateLimited` with status 429", sawLimit && onlyInvalidBefore, signups)

        // A declared error of the sign-in action, then the sign-in itself.
        do {
            _ = try await client.authLogin(AuthLoginInput(email: "nobody@example.com", password: "invoicing-demo"))
            check("an unknown email is the declared error `wrongLogin` with its message", false)
        } catch {
            check("an unknown email is the declared error `wrongLogin` with its message", error == .wrongLogin(KumiFailure(code: "wrong_login", status: 422, message: "Wrong email address or password.")), error)
        }
        do {
            let login = try await client.authLogin(AuthLoginInput(email: "ada@example.com", password: "invoicing-demo"))
            check("sign in", login.user_id == 1, login)
        } catch {
            check("sign in", false, error)
        }
        check("the client holds the session and handed it to onSession", client.session != nil && sessions.all.count == 1 && sessions.all[0] == client.session, sessions.all)

        // A page as data.
        do {
            let page = try await client.invoicesShow(InvoicesShowInput(id: 1))
            check("a page as JSON, typed", page.invoice.status == "draft" && page.invoice.total == 150000 && page.lines.count == 2 && page.invoice.sent_ms == nil && page.is_draft, page)
        } catch {
            check("a page as JSON, typed", false, error)
        }

        // A script that answers a file: the bytes, with the name and the type it was sent under.
        do {
            let csv = try await client.invoicesLinesCsv(InvoicesLinesCsvInput(id: 1))
            let text = String(decoding: csv.data, as: UTF8.self)
            check("a script that answers a file returns its bytes, name and type", csv.name == "invoice-1.csv" && csv.type == "text/csv" && text.contains("description,quantity,unit price,amount\r\n"), [csv.name, csv.type])
        } catch {
            check("a script that answers a file returns its bytes, name and type", false, error)
        }
        do {
            _ = try await client.invoicesLinesCsv(InvoicesLinesCsvInput(id: 3))
            check("and its declared error when there is no file to have", false)
        } catch {
            if case .notFound = error {
                check("and its declared error when there is no file to have", true)
            } else {
                check("and its declared error when there is no file to have", false, error)
            }
        }

        // A live page: the output now, then again after a change.
        let seen = Seen()
        let watching = Task {
            for await result in client.watchInvoicesShow(InvoicesShowInput(id: 1)) {
                await seen.add(result)
            }
        }
        await until("a subscription delivers the page as it is when it opens") { await seen.count() == 1 }
        if case .success(let first)? = await seen.at(0) {
            check("that first delivery is the current output", first.lines.count == 2, first)
        } else {
            check("that first delivery is the current output", false, await seen.at(0))
        }
        // No pause before the change: a stream's first line (`: open`) tells the client that it
        // is subscribed, and the client fetches once more at that line, so a change that lands
        // before the stream is subscribed is seen too.
        do {
            let added = try await client.invoicesAddLine(InvoicesAddLineInput(id: 1, description: "Hosting", quantity: 2, unit_price: 500))
            check("an action with typed input and output", added.total == 151000 && added.id == 1, added)
        } catch {
            check("an action with typed input and output", false, error)
        }
        await until("the subscription delivers the change") { await seen.count() == 2 }
        if case .success(let second)? = await seen.at(1) {
            check("the live update holds the new line and total", second.lines.count == 3 && second.invoice.total == 151000 && second.lines[2].description == "Hosting", second)
        } else {
            check("the live update holds the new line and total", false, await seen.at(1))
        }
        watching.cancel()
        _ = try? await client.invoicesAddLine(InvoicesAddLineInput(id: 1, description: "After stop", quantity: 1, unit_price: 1))
        try? await Task.sleep(nanoseconds: 300_000_000)
        check("a stopped subscription delivers nothing more", await seen.count() == 2, await seen.count())

        // Declared and built-in errors of an action.
        do {
            _ = try await client.invoicesAddLine(InvoicesAddLineInput(id: 2, description: "Late", quantity: 1, unit_price: 1))
            check("a declared error is its own case: `notADraft`, 409", false)
        } catch {
            if case .notADraft(let f) = error {
                check("a declared error is its own case: `notADraft`, 409", f.status == 409 && describe(error) == "not a draft", f)
            } else {
                check("a declared error is its own case: `notADraft`, 409", false, error)
            }
        }
        do {
            _ = try await client.invoicesAddLine(InvoicesAddLineInput(id: 1, description: "Zero", quantity: 0, unit_price: 1))
            check("a broken input rule is `invalid` with the field in `detail`", false)
        } catch {
            if case .invalid(let f) = error {
                check("a broken input rule is `invalid` with the field in `detail`", f.status == 422 && f.detail == "quantity: must be at least 1", f)
            } else {
                check("a broken input rule is `invalid` with the field in `detail`", false, error)
            }
        }
        do {
            _ = try await client.invoicesShow(InvoicesShowInput(id: 3))
            check("someone else's invoice is the declared `notFound`", false)
        } catch {
            if case .notFound = error {
                check("someone else's invoice is the declared `notFound`", true)
            } else {
                check("someone else's invoice is the declared `notFound`", false, error)
            }
        }
        do {
            _ = try await client.adminOverview()
            check("a page for another role is `forbidden`", false)
        } catch {
            if case .forbidden(let f) = error {
                check("a page for another role is `forbidden`", f.status == 403, f)
            } else {
                check("a page for another role is `forbidden`", false, error)
            }
        }

        // A session handed to a new client is the same caller.
        do {
            let mine = try await KumiClient(baseURL: base, session: client.session).invoicesList()
            check("a saved session signs a new client in", mine.invoices.count == 2, mine)
        } catch {
            check("a saved session signs a new client in", false, error)
        }

        // Sign out.
        do {
            let out = try await client.authLogout()
            check("sign out", out.signed_out && client.session == nil && sessions.all.count == 2 && sessions.all[1] == nil, sessions.all)
        } catch {
            check("sign out", false, error)
        }
        do {
            _ = try await client.invoicesList()
            check("signed out again", false)
        } catch {
            if case .unauthorized = error {
                check("signed out again", true)
            } else {
                check("signed out again", false, error)
            }
        }

        // A server that is not there is the catch-all case, with what happened in its failure.
        do {
            _ = try await KumiClient(baseURL: "http://127.0.0.1:9").invoicesList()
            check("an unreachable server is `unexpected` with code `network-error`", false)
        } catch {
            if case .unexpected(let f) = error {
                check("an unreachable server is `unexpected` with code `network-error`", f.code == "network-error" && f.status == 0, f)
            } else {
                check("an unreachable server is `unexpected` with code `network-error`", false, error)
            }
        }

        print("swift client: all steps passed")
    }
}
