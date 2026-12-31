// The proof for the Kotlin client: a command-line program run against a served examples/invoicing.
//   kotlinc Client.kt Scenario.kt -include-runtime -d scenario.jar && java -jar scenario.jar <the address the server printed>
import kumi.client.CustomersCreateInput
import kumi.client.KumiClient
import kumi.client.KumiFile
import kumi.client.KumiResult
import kumi.client.InvoicesAttachError
import kumi.client.InvoicesAttachInput
import kumi.client.InvoicesCreateWithLinesBilled
import kumi.client.InvoicesCreateWithLinesError
import kumi.client.InvoicesCreateWithLinesInput
import kumi.client.InvoicesCreateWithLinesLine
import kumi.client.InvoicesAddLineError
import kumi.client.InvoicesAddLineInput
import kumi.client.InvoicesShowError
import kumi.client.InvoicesShowInput
import kumi.client.InvoicesShowOutput
import kumi.client.AuthLoginError
import kumi.client.AuthLoginInput
import kumi.client.AuthSignupError
import kumi.client.AuthSignupInput
import kumi.client.InvoicesListError
import kumi.client.InvoicesLinesCsvInput
import kumi.client.AdminOverviewError
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.system.exitProcess

fun check(what: String, ok: Boolean, got: Any? = null) {
    if (!ok) {
        println("FAILED: $what" + (if (got == null) "" else " · got $got"))
        exitProcess(1)
    }
    println("ok: $what")
}

fun until(what: String, test: () -> Boolean) {
    var tries = 0
    while (tries < 100 && !test()) {
        Thread.sleep(50)
        tries++
    }
    check(what, test())
}

/** Every error of a script is a constant; a `when` that forgets one does not compile. */
fun describe(e: InvoicesAddLineError): String = when (e) {
    InvoicesAddLineError.NOT_FOUND -> "no such invoice"
    InvoicesAddLineError.NOT_A_DRAFT -> "not a draft"
    InvoicesAddLineError.TOTAL_TOO_LARGE -> "too large"
    InvoicesAddLineError.INVALID -> "invalid input"
    InvoicesAddLineError.UNAUTHORIZED -> "sign in"
    InvoicesAddLineError.FORBIDDEN -> "not allowed"
    InvoicesAddLineError.BAD_REQUEST -> "unreadable"
    InvoicesAddLineError.UNEXPECTED -> "unexpected"
}

fun main(args: Array<String>) {
    val base = args.firstOrNull() ?: error("usage: java -jar scenario.jar <the address the server printed, as http://host:port>")
    val sessions = CopyOnWriteArrayList<String?>()
    val client = KumiClient(base, onSession = { sessions.add(it) })

    // Nobody is signed in: a built-in error, as a typed value.
    val anonymous = client.invoicesList()
    check("signed out, a page answers the typed error `UNAUTHORIZED`", anonymous is KumiResult.Failed && anonymous.error == InvoicesListError.UNAUTHORIZED && anonymous.failure.status == 401, anonymous)

    // A script with a `limit`: a call over it is the named error `RATE_LIMITED`, and until then
    // each call got as far as the input rules (the limit counts calls, whatever comes of them).
    var sawLimit = false
    var onlyInvalidBefore = true
    var signups = 0
    while (signups < 25 && !sawLimit && onlyInvalidBefore) {
        signups += 1
        val r = client.authSignup(AuthSignupInput(email = "x@example.com", name = "X", password = "short"))
        if (r is KumiResult.Failed && r.error == AuthSignupError.RATE_LIMITED) {
            sawLimit = r.failure.status == 429 && r.failure.message == "Too many requests. Try again in a moment."
            onlyInvalidBefore = sawLimit
        } else if (!(r is KumiResult.Failed && r.error == AuthSignupError.INVALID)) {
            onlyInvalidBefore = false
        }
    }
    check("over a script's limit the call is the named error `RATE_LIMITED` with status 429", sawLimit && onlyInvalidBefore, "$signups calls")

    // A declared error of the sign-in action, then the sign-in itself.
    val nobody = client.authLogin(AuthLoginInput(email = "nobody@example.com", password = "invoicing-demo"))
    check("an unknown email is the declared error `WRONG_LOGIN` with its message", nobody is KumiResult.Failed && nobody.error == AuthLoginError.WRONG_LOGIN && nobody.failure.status == 422 && nobody.failure.message == "Wrong email address or password.", nobody)
    val login = client.authLogin(AuthLoginInput(email = "ada@example.com", password = "invoicing-demo"))
    check("sign in", login is KumiResult.Ok && login.value.user_id == 1L, login)
    check("the client holds the session and handed it to onSession", client.session != null && sessions.size == 1 && sessions[0] == client.session, sessions)

    // A page as data.
    val page = client.invoicesShow(InvoicesShowInput(id = 1))
    check("a page as JSON, typed", page is KumiResult.Ok && page.value.invoice.status == "draft" && page.value.invoice.total == 150000L && page.value.lines.size == 2 && page.value.invoice.sent_ms == null && page.value.is_draft, page)

    // A script that answers a file: the bytes, with the name and the type it was sent under.
    val csv = client.invoicesLinesCsv(InvoicesLinesCsvInput(id = 1))
    check("a script that answers a file returns its bytes, name and type", csv is KumiResult.Ok && csv.value.name == "invoice-1.csv" && csv.value.type == "text/csv" && csv.value.bytes.toString(Charsets.UTF_8).contains("description,quantity,unit price,amount\r\n"), csv)

    // A live page: the output now, then again after a change.
    val seen = CopyOnWriteArrayList<KumiResult<InvoicesShowOutput, InvoicesShowError>>()
    val watching = client.watchInvoicesShow(InvoicesShowInput(id = 1)) { seen.add(it) }
    until("a subscription delivers the page as it is when it opens") { seen.size == 1 }
    val first = seen[0]
    check("that first delivery is the current output", first is KumiResult.Ok && first.value.lines.size == 2, first)
    val added = client.invoicesAddLine(InvoicesAddLineInput(id = 1, description = "Hosting", quantity = 2, unit_price = 500))
    check("an action with typed input and output", added is KumiResult.Ok && added.value.total == 151000L && added.value.id == 1L, added)
    until("the subscription delivers the change") { seen.size == 2 }
    val second = seen[1]
    check("the live update holds the new line and total", second is KumiResult.Ok && second.value.lines.size == 3 && second.value.invoice.total == 151000L && second.value.lines[2].description == "Hosting", second)
    // A second change on the same stream is pushed as a patch, not as a whole page: it is a push like any other.
    val more = client.invoicesAddLine(InvoicesAddLineInput(id = 1, description = "Domain", quantity = 1, unit_price = 100))
    check("a second action", more is KumiResult.Ok && more.value.total == 151100L, more)
    until("the subscription delivers a second change") { seen.size == 3 }
    val third = seen[2]
    check("the second live update holds both new lines", third is KumiResult.Ok && third.value.lines.size == 4 && third.value.invoice.total == 151100L, third)
    // A call that changes nothing the page shows: the stream may push, and the subscription stays silent.
    val elsewhere = client.customersCreate(CustomersCreateInput(name = "Tailspin", email = "ap@tailspin.example"))
    check("a change the page does not show", elsewhere is KumiResult.Ok, elsewhere)
    Thread.sleep(500)
    check("a subscription is silent while its page stays the same", seen.size == 3, seen.size)
    watching.close()
    client.invoicesAddLine(InvoicesAddLineInput(id = 1, description = "After stop", quantity = 1, unit_price = 1))
    Thread.sleep(300)
    check("a stopped subscription delivers nothing more", seen.size == 3, seen.size)

    // Declared and built-in errors of an action.
    val sent = client.invoicesAddLine(InvoicesAddLineInput(id = 2, description = "Late", quantity = 1, unit_price = 1))
    check("a declared error is its own constant: `NOT_A_DRAFT`, 409", sent is KumiResult.Failed && sent.error == InvoicesAddLineError.NOT_A_DRAFT && sent.failure.status == 409 && describe(sent.error) == "not a draft", sent)
    val broken = client.invoicesAddLine(InvoicesAddLineInput(id = 1, description = "Zero", quantity = 0, unit_price = 1))
    check("a broken input rule is `INVALID` with the field in `detail`", broken is KumiResult.Failed && broken.error == InvoicesAddLineError.INVALID && broken.failure.status == 422 && broken.failure.detail == "quantity: must be at least 1", broken)
    val foreign = client.invoicesShow(InvoicesShowInput(id = 3))
    check("someone else's invoice is the declared `NOT_FOUND`", foreign is KumiResult.Failed && foreign.error == InvoicesShowError.NOT_FOUND, foreign)
    val admin = client.adminOverview()
    check("a page for another role is `FORBIDDEN`", admin is KumiResult.Failed && admin.error == AdminOverviewError.FORBIDDEN && admin.failure.status == 403, admin)

    // A session handed to a new client is the same caller.
    val mine = KumiClient(base, session = client.session).invoicesList()
    check("a saved session signs a new client in", mine is KumiResult.Ok && mine.value.invoices.size == 2, mine)

    // A file in a call: its bytes travel inside the JSON body, and the server reads what they are.
    val pdf = "%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n".toByteArray(Charsets.US_ASCII)
    val attached = client.invoicesAttach(InvoicesAttachInput(id = 1, doc = KumiFile("receipt.pdf", "application/pdf", pdf)))
    check("a call sends a file", attached is KumiResult.Ok && attached.value.id == 1L && attached.value.file_name == "receipt.pdf" && attached.value.attachment >= 1L, attached)
    val page2 = client.invoicesShow(InvoicesShowInput(id = 1))
    check("the page lists the file with its size", page2 is KumiResult.Ok && page2.value.attachments.any { it.name == "receipt.pdf" && it.size == pdf.size.toLong() }, page2)
    val notAPdf = client.invoicesAttach(InvoicesAttachInput(id = 1, doc = KumiFile("receipt.pdf", "application/pdf", "<html><script>alert(1)</script></html>".toByteArray())))
    check("a page said to be a PDF is `INVALID`, with the field", notAPdf is KumiResult.Failed && notAPdf.error == InvoicesAttachError.INVALID && (notAPdf.failure.detail ?: "").startsWith("doc:"), notAPdf)

    // Nested input and output: a list of a declared type each way.
    val lines = listOf(
        InvoicesCreateWithLinesLine(description = "  Design  ", quantity = 2, unit_price = 15000),
        InvoicesCreateWithLinesLine(description = "Build \"v2\"", quantity = 3, unit_price = 12050),
    )
    val created = client.invoicesCreateWithLines(InvoicesCreateWithLinesInput(customer_id = 1, note = "Website work", lines = lines))
    check(
        "an invoice with its lines in one call, and the stored lines back as objects",
        created is KumiResult.Ok && created.value.total == 66150L && created.value.lines.size == 2 &&
            created.value.lines[0] == InvoicesCreateWithLinesBilled(line_id = created.value.lines[0].line_id, description = "Design", amount = 30000) &&
            created.value.lines[1].description == "Build \"v2\"" && created.value.lines[1].amount == 36150L,
        created,
    )
    val badLine = client.invoicesCreateWithLines(InvoicesCreateWithLinesInput(customer_id = 1, lines = lines + InvoicesCreateWithLinesLine("Zero", 0, 1)))
    check("a broken line is `INVALID`, with its place", badLine is KumiResult.Failed && badLine.error == InvoicesCreateWithLinesError.INVALID && badLine.failure.detail == "lines[2].quantity: must be at least 1", badLine)

    // Sign out.
    val out = client.authLogout()
    check("sign out", out is KumiResult.Ok && out.value.signed_out && client.session == null && sessions.size == 2 && sessions[1] == null, sessions)
    val after = client.invoicesList()
    check("signed out again", after is KumiResult.Failed && after.error == InvoicesListError.UNAUTHORIZED, after)

    // A server that is not there is the catch-all constant, with what happened in its failure.
    val gone = KumiClient("http://127.0.0.1:9").invoicesList()
    check("an unreachable server is `UNEXPECTED` with code `network-error`", gone is KumiResult.Failed && gone.error == InvoicesListError.UNEXPECTED && gone.failure.code == "network-error" && gone.failure.status == 0, gone)

    println("kotlin client: all steps passed")
    exitProcess(0)
}
