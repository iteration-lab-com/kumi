import html
import urllib.parse
import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("JSON notes API"):
        r = t.post("/invoices/1/notes", ME, {"body": "  Called <customer> & confirmed  "})
        nid = r.get("id")
        t.check("JSON POST creates trimmed note", r.status == 200 and isinstance(nid, int) and r.get("body") == "Called <customer> & confirmed", f"got {r!r}")
        rl = t.get("/invoices/1/notes", ME)
        notes = rl.get("notes") or []
        t.eq("JSON GET lists note", (rl.status, rl.get("invoice_id"), len(notes), notes[0]["body"]), (200, 1, 1, "Called <customer> & confirmed"))

    with t.group("HTML form submit, redirect, and 422 re-render"):
        rh = t.get("/invoices/1/notes", ME, accept="text/html")
        t.eq("HTML GET status and type", (rh.status, rh.type), (200, "text/html"))
        t.check("HTML escapes note body", "<customer>" not in rh.text and "Called <customer> & confirmed" in html.unescape(rh.text), rh.text[:400])
        t.check("HTML contains POST form", 'action="/invoices/1/notes"' in rh.text, rh.text[:500])

        # Valid browser form POST -> 303 redirect
        form_ok = urllib.parse.urlencode({"body": "Second note"}).encode()
        r303 = t.request("POST", "/invoices/1/notes", ME, body=form_ok, accept="text/html", headers={"Content-Type": "application/x-www-form-urlencoded"})
        # A Location may be a path or a full address (RFC 9110, 10.2.2); some frameworks always write the full one.
        where = urllib.parse.urlsplit(r303.headers.get("location") or "").path
        t.eq("valid HTML form POST redirects 303", (r303.status, where), (303, "/invoices/1/notes"))

        # Invalid browser form POST -> 422 HTML re-render with form
        form_bad = urllib.parse.urlencode({"body": "   "}).encode()
        r422 = t.request("POST", "/invoices/1/notes", ME, body=form_bad, accept="text/html", headers={"Content-Type": "application/x-www-form-urlencoded"})
        t.eq("blank HTML form POST returns 422 HTML", (r422.status, r422.type), (422, "text/html"))
        t.check("422 HTML re-renders form", 'action="/invoices/1/notes"' in r422.text, r422.text[:400])

        # Newest first ordering check
        notes2 = t.get("/invoices/1/notes", ME).get("notes") or []
        t.eq("notes ordered newest first", [n["body"] for n in notes2], ["Second note", "Called <customer> & confirmed"])

    with t.group("refusals"):
        t.status("other user's notes GET is 404", t.get("/invoices/1/notes", OTHER), 404, "not_found")
        t.status("other user's notes POST is 404", t.post("/invoices/1/notes", OTHER, {"body": "x"}), 404, "not_found")
        t.status("signed out GET is 401", t.get("/invoices/1/notes", None), 401, "unauthorized")
        t.eq("blank JSON body is 422", t.post("/invoices/1/notes", ME, {"body": "   "}).status, 422)

    app.spec(t)
