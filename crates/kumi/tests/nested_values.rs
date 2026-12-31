//! Nested input and output: objects with named, typed fields and lists of them, declared
//! under `[types.<Name>]`. What the checker says, what examples can give and expect, and
//! what a running server takes as JSON and as a form, with every refusal naming its place.
use crate::kotlin;
use crate::pgkit;
use pgkit::*;
use std::path::PathBuf;

const TYPES: &str = r#"
[types.Line]
sku = { type = "text", min = 1, max = 20, trim = true }
quantity = { type = "int", min = 1, max = 100 }
note = { type = "text?", max = 40 }
tags = { type = "list:text", max_items = 3, max = 10 }
gift = "Gift?"

[types.Gift]
message = { type = "text", max = 60 }
wrapped = "bool"

[types.Address]
street = { type = "text", min = 1, max = 80 }
zip = { type = "text", min = 4, max = 10 }
"#;

const PLACE: &str = r#"kind = "action"
route = "POST /orders"
actor = "user"
redirect = "/orders/{id}"
form = "orders/blank"
TYPES
[input]
customer = { type = "text", min = 1, max = 40 }
lines = { type = "list:Line", min_items = 1, max_items = 5 }
ship_to = "Address"
bill_to = "Address?"

[output]
id = "int"
units = "int"
lines = "list:Line"
ship_to = "Address"
bill_to = "Address?"

[errors]

[effects]
write = ["orders", "order_lines"]

[query.order]
sql = "INSERT INTO orders (customer, zip) VALUES (:customer, :zip)RETURNING"
args = { customer = "text", zip = "text" }
returns = "id"

[query.line]
sql = "INSERT INTO order_lines (order_id, sku, quantity, gift) VALUES (:order_id, :sku, :quantity, :gift)"
args = { order_id = "int", sku = "text", quantity = "int", gift = "text?" }
returns = "exec"

[[example]]
name = "an order with its lines, all in one call"
input = { customer = "Ada", ship_to = { street = "Main St 1", zip = "8000" }, lines = [{ sku = " P-1 ", quantity = 2, tags = ["a4", "white"], gift = { message = "Enjoy", wrapped = true } }, { sku = "I-9", quantity = 1, note = "black" }] }
ok = { id = 1, units = 3, lines = [{ sku = "P-1", quantity = 2, tags = ["a4", "white"], gift = { message = "Enjoy", wrapped = true } }, { sku = "I-9", note = "black" }], ship_to = { zip = "8000" }, bill_to = false }
db = [{ sql = "SELECT COUNT(*) FROM order_lines WHERE order_id = 1", is = 2 }, { sql = "SELECT gift FROM order_lines WHERE sku = 'P-1'", is = "Enjoy" }]

[[example]]
name = "a second address, when it is given"
input = { customer = "Bo", ship_to = { street = "Quay 2", zip = "9000" }, bill_to = { street = "Office 5", zip = "1000" }, lines = [{ sku = "X", quantity = 5 }] }
ok = { units = 5, bill_to = { street = "Office 5" }, lines = 1 }

[[example]]
name = "a line with no units is refused, and nothing of the order is stored"
input = { customer = "Cy", ship_to = { street = "Main St 1", zip = "8000" }, lines = [{ sku = "P-1", quantity = 2 }, { sku = "P-2", quantity = 0 }] }
err = "invalid"
db = [{ sql = "SELECT COUNT(*) FROM orders", is = 0 }]
# The form's page again: every field under the name the form gave it, and the reason at its place.
html_contains = ["name=\"lines[1].sku\" value=\"P-2\"", "name=\"lines[1].quantity\" value=\"0\"", "<em>second: must be at least 1</em>", "name=\"ship_to.zip\" value=\"8000\"", "name=\"customer\" value=\"Cy\""]
html_lacks = ["<em>first:", "<em>zip:"]

[[example]]
name = "no lines is no order"
input = { customer = "Di", ship_to = { street = "Main St 1", zip = "8000" } }
err = "invalid"

[[example]]
name = "an address without its zip is refused"
input = { customer = "Ed", ship_to = { street = "Main St 1" }, lines = [{ sku = "X", quantity = 1 }] }
err = "invalid"
"#;

const PLACE_BODY: &str = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id = cx.db.order(&input.customer, &input.ship_to.zip)?;
    let mut units = 0;
    for line in &input.lines {
        let gift = line.gift.as_ref().map(|g| g.message.as_str());
        cx.db.line(id, &line.sku, line.quantity, gift)?;
        units += line.quantity;
    }
    Ok(Output { id, units, lines: input.lines.clone(), ship_to: input.ship_to.clone(), bill_to: input.bill_to.clone() })
}
"#;

/// What an order would come to, for anybody: nested both ways, with no caller to sign in.
const QUOTE: &str = r#"kind = "action"
route = "POST /quote"
actor = "public"
TYPES
[types.Total]
units = "int"
gifts = "int"

[input]
lines = { type = "list:Line", min_items = 1, max_items = 5 }
ship_to = "Address?"

[output]
total = "Total"
lines = "list:Line"
zip = "text?"

[errors]

[effects]

[[example]]
name = "counts units and gifts"
input = { lines = [{ sku = "A", quantity = 2, gift = { message = "Hi", wrapped = false } }, { sku = "B", quantity = 3 }], ship_to = { street = "Main St 1", zip = "8000" } }
ok = { total = { units = 5, gifts = 1 }, lines = 2, zip = "8000" }
"#;

const QUOTE_BODY: &str = r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut total = Total { units: 0, gifts: 0 };
    for line in &input.lines {
        total.units += line.quantity;
        if line.gift.is_some() {
            total.gifts += 1;
        }
    }
    let zip = input.ship_to.as_ref().map(|a| a.zip.clone());
    Ok(Output { total, lines: input.lines, zip })
}
"#;

/// The page that holds the form of `orders/place`: two lines and an address, each field
/// named by its place.
const BLANK: &str = r#"kind = "page"
route = "GET /new-order"
actor = "user"
title = "New order"

[input]

[output]
rows = "int"

[effects]

[[example]]
name = "an empty form"
input = {}
ok = { rows = 2 }
html_contains = ["name=\"lines[0].sku\" value=\"\"", "name=\"ship_to.zip\" value=\"\""]
html_lacks = ["<em>"]
"#;

const BLANK_VIEW: &str = r#"<main><form method="post" action="/orders">
{% if form_error %}<p class="error">{{ form_error }}</p>{% end %}
<input name="customer" value="{{ form.customer }}">
<input name="ship_to.street" value="{{ form.ship_to.street }}"><input name="ship_to.zip" value="{{ form.ship_to.zip }}">{% if invalid.ship_to.zip %}<em>zip: {{ invalid.ship_to.zip }}</em>{% end %}
<input name="lines[0].sku" value="{{ form.lines[0].sku }}"><input name="lines[0].quantity" value="{{ form.lines[0].quantity }}">{% if invalid.lines[0].quantity %}<em>first: {{ invalid.lines[0].quantity }}</em>{% end %}
<input name="lines[1].sku" value="{{ form.lines[1].sku }}"><input name="lines[1].quantity" value="{{ form.lines[1].quantity }}">{% if invalid.lines[1].quantity %}<em>second: {{ invalid.lines[1].quantity }}</em>{% end %}
<input name="lines[0].gift.message" value="{{ form.lines[0].gift.message }}">
{% if invalid.lines %}<em>lines: {{ invalid.lines }}</em>{% end %}
<button>Order {{ rows }} lines</button></form></main>
"#;

const SHOW: &str = r#"kind = "page"
route = "GET /orders/:id"
actor = "user"
title = "Order {{ id }}"

[types.Line]
sku = { type = "text", max = 20 }
quantity = "int"
gift = { type = "text?", max = 60 }

[types.Total]
units = "int"
lines = "int"

[input]
id = "int"

[output]
id = "int"
lines = "list:Line"
total = "Total"
first = "Line?"

[effects]
read = ["order_lines"]

[query.lines]
sql = "SELECT sku, quantity, gift FROM order_lines WHERE order_id = :id ORDER BY id"
args = { id = "int" }
returns = "many"

[[example]]
name = "the lines of an order, as objects"
seed = "INSERT INTO orders (id, customer, zip) VALUES (4, 'Ada', '8000'); INSERT INTO order_lines (order_id, sku, quantity, gift) VALUES (4, 'P-1', 2, 'Enjoy'), (4, 'I-9', 1, NULL);"
input = { id = 4 }
ok = { lines = [{ sku = "P-1", quantity = 2, gift = "Enjoy" }, { sku = "I-9" }], total = { units = 3, lines = 2 }, first = { sku = "P-1" } }
html_contains = ["<li>P-1 x 2 (Enjoy)</li>", "<li>I-9 x 1</li>", "3 units in 2 lines", "first: P-1"]

[[example]]
name = "an order without lines"
input = { id = 9 }
ok = { lines = 0, total = { units = 0 }, first = false }
html_contains = ["0 units in 0 lines"]
html_lacks = ["first:"]
"#;

const SHOW_BODY: &str = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut lines = Vec::new();
    let mut units = 0;
    for row in cx.db.lines(input.id)? {
        units += row.quantity;
        lines.push(Line { sku: row.sku, quantity: row.quantity, gift: row.gift });
    }
    let total = Total { units, lines: lines.len() as i64 };
    let first = lines.first().cloned();
    Ok(Output { id: input.id, lines, total, first })
}
"#;

const SHOW_VIEW: &str = "<main><ul>{% for line in lines %}<li>{{ line.sku }} x {{ line.quantity }}{% if line.gift %} ({{ line.gift }}){% end %}</li>{% end %}</ul><p>{{ total.units }} units in {{ total.lines }} lines</p>{% if first %}<p>first: {{ first.sku }}</p>{% end %}</main>\n";

fn app(name: &str, postgres: bool) -> PathBuf {
    let dir = tmp(name);
    // The invariant says what the bounds of a line say. The property test draws lines
    // beyond them now and then; the rules hold those off before a body runs, so no call
    // of any sequence may store one.
    let invariant = "\n[[invariant]]\nname = \"a stored line is within the bounds of a line\"\nsql = \"SELECT COUNT(*) FROM order_lines WHERE quantity < 1 OR quantity > 100 OR LENGTH(sku) < 1 OR LENGTH(sku) > 20\"\nis = 0\n";
    write(&dir, "kumi.toml", &format!("name = \"orders\"\n{}{invariant}", if postgres { "database = \"postgres\"\n" } else { "" }));
    let id = if postgres { "BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY" } else { "INTEGER PRIMARY KEY" };
    write(
        &dir,
        "schema.sql",
        &format!(
            "CREATE TABLE orders (id {id}, customer TEXT NOT NULL, zip TEXT NOT NULL);\nCREATE TABLE order_lines (id {id}, order_id BIGINT NOT NULL, sku TEXT NOT NULL, quantity BIGINT NOT NULL, gift TEXT);\nCREATE INDEX order_lines_order ON order_lines (order_id);\n"
        ),
    );
    script(&dir, "orders/place", &PLACE.replace("TYPES", TYPES).replace("RETURNING", if postgres { " RETURNING id" } else { "" }), PLACE_BODY);
    script(&dir, "orders/quote", &QUOTE.replace("TYPES", TYPES), QUOTE_BODY);
    script(&dir, "orders/show", SHOW, SHOW_BODY);
    script(&dir, "orders/blank", BLANK, "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { rows: 2 })\n}\n");
    write(&dir, "scripts/orders/blank/view.html", BLANK_VIEW);
    write(&dir, "scripts/orders/show/view.html", SHOW_VIEW);
    dir
}

fn post(addr: &str, path: &str, ctype: &str, accept: &str, body: &str) -> (u16, String, String) {
    request(addr, "POST", path, &[("content-type", ctype), ("accept", accept), ("x-kumi-actor", "1:user")], body)
}

/// What must hold on either database, against a running server.
fn nested_works(addr: &str) {
    // JSON in, JSON out: the same shape both ways.
    let order = r#"{"customer":"Ada","ship_to":{"street":"Main St 1","zip":"8000"},"lines":[{"sku":" P-1 ","quantity":2,"tags":["a4"],"gift":{"message":"Enjoy","wrapped":true}},{"sku":"I-9","quantity":1}]}"#;
    let (status, _, body) = post(addr, "/orders", "application/json", "application/json", order);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        r#"{"id":1,"units":3,"lines":[{"sku":"P-1","quantity":2,"note":null,"tags":["a4"],"gift":{"message":"Enjoy","wrapped":true}},{"sku":"I-9","quantity":1,"note":null,"tags":[],"gift":null}],"ship_to":{"street":"Main St 1","zip":"8000"},"bill_to":null}"#
    );
    // Every refusal names the place of what broke a rule, at any depth, and stores nothing.
    for (broken, at) in [
        (order.replace("\"quantity\":1", "\"quantity\":0"), "lines[1].quantity: must be at least 1"),
        (order.replace("\"quantity\":1", "\"quantity\":\"1\""), "lines[1].quantity: must be a whole number"),
        (order.replace("\"sku\":\"I-9\",", ""), "lines[1].sku: is required"),
        (order.replace("\"message\":\"Enjoy\"", &format!("\"message\":\"{}\"", "x".repeat(61))), "lines[0].gift.message: must be at most 60 characters"),
        (order.replace("[\"a4\"]", "[\"a\",\"b\",\"c\",\"d\"]"), "lines[0].tags: must have at most 3 items"),
        (order.replace("\"zip\":\"8000\"", "\"zip\":\"80\""), "ship_to.zip: must be at least 4 characters"),
        (order.replace("\"ship_to\":{\"street\":\"Main St 1\",\"zip\":\"8000\"},", ""), "ship_to: is required"),
        (order.replace("{\"sku\":\"I-9\",\"quantity\":1}", &["{\"sku\":\"I-9\",\"quantity\":1}"; 5].join(",")), "lines: must have at most 5 items"),
        (order.replace("\"lines\":[", "\"lines\":{\"0\":[").replace("}]}", "}]}}"), "lines: must be a list"),
        (order.replace("\"ship_to\":{", "\"bill_to\":7,\"ship_to\":{"), "bill_to: must be an object"),
    ] {
        let (status, _, body) = post(addr, "/orders", "application/json", "application/json", &broken);
        assert_eq!(status, 422, "{at}: {body}");
        assert!(body.contains("\"error\":\"invalid\"") && body.contains(&format!("\"detail\":\"{at}\"")), "{at}: {body}");
    }
    // A form spells the same places in its field names, and the refusal reads the same.
    let form = "customer=Bo&ship_to.street=Quay+2&ship_to.zip=9000&lines%5B0%5D.sku=X-1&lines%5B0%5D.quantity=4&lines%5B0%5D.tags=red&lines%5B0%5D.tags=big&lines%5B1%5D.sku=X-2&lines%5B1%5D.quantity=1&lines%5B1%5D.gift.message=Hi&lines%5B1%5D.gift.wrapped=on";
    let (status, head, body) = post(addr, "/orders", "application/x-www-form-urlencoded", "text/html", form);
    assert_eq!(status, 303, "{head}{body}");
    assert!(head.to_ascii_lowercase().contains("location: /orders/2"), "{head}");
    let (status, _, body) = post(addr, "/orders", "application/x-www-form-urlencoded", "application/json", &form.replace("quantity=4", "quantity=four"));
    assert_eq!(status, 422, "{body}");
    assert!(body.contains("lines[0].quantity: must be a whole number"), "{body}");
    // A browser gets the form's page again: every field filled in under the name the form
    // gave it, and the reason where the refusal's place says.
    let (status, _, page) = post(addr, "/orders", "application/x-www-form-urlencoded", "text/html", &form.replace("quantity=4", "quantity=four"));
    assert_eq!(status, 422, "{page}");
    for shown in [
        "name=\"customer\" value=\"Bo\"",
        "name=\"ship_to.street\" value=\"Quay 2\"",
        "name=\"lines[0].sku\" value=\"X-1\"",
        "name=\"lines[0].quantity\" value=\"four\"",
        "<em>first: must be a whole number</em>",
        "name=\"lines[1].sku\" value=\"X-2\"",
        "name=\"lines[1].quantity\" value=\"1\"",
        "name=\"lines[0].gift.message\" value=\"\"",
    ] {
        assert!(page.contains(shown), "{shown} is not in:\n{page}");
    }
    assert!(!page.contains("<em>second:") && !page.contains("<em>lines:"), "{page}");
    // A rule of the list itself is refused at the list.
    let (status, _, page) = post(addr, "/orders", "application/x-www-form-urlencoded", "text/html", "customer=Bo&ship_to.street=Quay+2&ship_to.zip=9000");
    assert_eq!(status, 422, "{page}");
    assert!(page.contains("<em>lines: must have at least one item</em>") && page.contains("name=\"ship_to.zip\" value=\"9000\""), "{page}");
    // The page gives the lines as objects, to a JSON caller and in its view.
    let (status, _, body) = request(addr, "GET", "/orders/2", &[("accept", "application/json"), ("x-kumi-actor", "1:user")], "");
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        r#"{"id":2,"lines":[{"sku":"X-1","quantity":4,"gift":null},{"sku":"X-2","quantity":1,"gift":"Hi"}],"total":{"units":5,"lines":2},"first":{"sku":"X-1","quantity":4,"gift":null}}"#
    );
    let (_, _, html) = request(addr, "GET", "/orders/2", &[("accept", "text/html"), ("x-kumi-actor", "1:user")], "");
    assert!(html.contains("<li>X-1 x 4</li><li>X-2 x 1 (Hi)</li>") && html.contains("5 units in 2 lines") && html.contains("first: X-1"), "{html}");
}

#[test]
fn an_order_with_its_lines_is_one_typed_call() {
    let dir = app("nested", false);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    // Both engines run these scripts, and agree on every call.
    assert!(!out.contains("not run by kumi's interpreter"), "{out}");
    let (ok, engines) = kumi(&dir, &["engines"]);
    assert!(ok && engines.contains("4 identical") && engines.contains("0 different") && engines.contains("0 not run"), "{engines}");
    let binary = build_plain(&dir);
    let db = tmp("nested.db");
    let s = Server::start(&binary, db.to_str().unwrap(), "nested", &[]).unwrap();
    nested_works(&s.addr);
    // A view that names a place the form does not have is refused by the check, with the
    // places it has.
    write(&dir, "scripts/orders/blank/view.html", &BLANK_VIEW.replace("form.lines[1].sku", "form.lines[1].skew"));
    let (ok, said) = kumi(&dir, &["check"]);
    assert!(
        !ok && said.contains("`form` has no field `lines[1].skew`") && said.contains("lines[].sku, lines[].quantity") && said.contains("ship_to.zip"),
        "{said}"
    );
    write(&dir, "scripts/orders/blank/view.html", BLANK_VIEW);
    // What the contract says to whoever reads it.
    let (ok, shown) = kumi(&dir, &["show", "orders/place"]);
    assert!(ok && shown.contains("lines: Vec<Line>") && shown.contains("struct Line") && shown.contains("gift: Option<Gift>"), "{shown}");
}

#[test]
fn on_postgres_nested_values_read_the_same() {
    let Some(pg) = Pg::start("nested") else { return };
    let dir = app("nested-pg", true);
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let binary = build(&pg, &dir);
    pg.schema("nested");
    let s = Server::start(&binary, &pg.db("nested"), "nested-pg", &[]).unwrap();
    nested_works(&s.addr);
}

const TS_SCENARIO: &str = r#"import { KumiClient } from "./client";
import type { OrdersQuoteLine, OrdersQuoteAddress } from "./client";

declare const process: { argv: string[]; exit(code: number): never };

const client = new KumiClient({ baseUrl: process.argv[2] ?? "" });
let steps = 0;
function ok(what: string, holds: boolean, got: unknown) {
  if (!holds) {
    console.error(`FAILED: ${what}: ${JSON.stringify(got)}`);
    process.exit(1);
  }
  steps++;
  console.log(`ok: ${what}`);
}

const lines: OrdersQuoteLine[] = [
  { sku: "A", quantity: 2, tags: ["red"], gift: { message: "Hi", wrapped: true } },
  { sku: "B", quantity: 3, tags: [], note: "last" },
];
const shipTo: OrdersQuoteAddress = { street: "Main St 1", zip: "8000" };
const quote = await client.ordersQuote({ lines, ship_to: shipTo });
ok("an order's lines travel as objects", quote.ok && quote.value.total.units === 5 && quote.value.total.gifts === 1 && quote.value.zip === "8000", quote);
ok(
  "and come back as objects",
  quote.ok && quote.value.lines.length === 2 && quote.value.lines[0]?.gift?.message === "Hi" && quote.value.lines[1]?.note === "last" && quote.value.lines[1]?.gift === null,
  quote,
);
const broken = await client.ordersQuote({ lines: [{ sku: "A", quantity: 2, tags: [] }, { sku: "B", quantity: 0, tags: [] }] });
ok("a broken line is `invalid`, with its place", !broken.ok && broken.error === "invalid" && broken.detail === "lines[1].quantity: must be at least 1", broken);

console.log(`typescript: all ${steps} steps passed`);
"#;

const SWIFT_SCENARIO: &str = r#"import Foundation

@main
struct Scenario {
    static func main() async {
        guard CommandLine.arguments.count > 1 else { fatalError("usage: scenario <the address the server printed, as http://host:port>") }
        let client = KumiClient(baseURL: CommandLine.arguments[1])
        let lines = [
            OrdersQuoteLine(sku: "A", quantity: 2, tags: ["red"], gift: OrdersQuoteGift(message: "Hi", wrapped: true)),
            OrdersQuoteLine(sku: "B", quantity: 3, note: "last", tags: []),
        ]
        do {
            let out = try await client.ordersQuote(OrdersQuoteInput(lines: lines, ship_to: OrdersQuoteAddress(street: "Main St 1", zip: "8000")))
            guard out.total.units == 5, out.total.gifts == 1, out.zip == "8000" else { print("FAILED: \(out)"); exit(1) }
            print("ok: an order's lines travel as objects")
            guard out.lines.count == 2, out.lines[0].gift?.message == "Hi", out.lines[1].note == "last", out.lines[1].gift == nil else { print("FAILED: \(out.lines)"); exit(1) }
            print("ok: and come back as objects")
        } catch {
            print("FAILED: \(error)")
            exit(1)
        }
        do {
            _ = try await client.ordersQuote(OrdersQuoteInput(lines: [OrdersQuoteLine(sku: "A", quantity: 0, tags: [])]))
            print("FAILED: a line with no units was taken")
            exit(1)
        } catch {
            if case .invalid = error {
                print("ok: a broken line is `invalid`")
            } else {
                print("FAILED: \(error)")
                exit(1)
            }
        }
        print("swift: all steps passed")
    }
}
"#;

const KOTLIN_SCENARIO: &str = r#"import kumi.client.KumiClient
import kumi.client.KumiResult
import kumi.client.OrdersQuoteAddress
import kumi.client.OrdersQuoteError
import kumi.client.OrdersQuoteGift
import kumi.client.OrdersQuoteInput
import kumi.client.OrdersQuoteLine
import kotlin.system.exitProcess

fun ok(what: String, holds: Boolean, got: Any?) {
    if (!holds) {
        println("FAILED: $what: $got")
        exitProcess(1)
    }
    println("ok: $what")
}

fun main(args: Array<String>) {
    val client = KumiClient(args[0])
    val lines = listOf(
        OrdersQuoteLine(sku = "A", quantity = 2, tags = listOf("red"), gift = OrdersQuoteGift(message = "Hi \"you\"", wrapped = true)),
        OrdersQuoteLine(sku = "B", quantity = 3, note = "last"),
    )
    val quote = client.ordersQuote(OrdersQuoteInput(lines = lines, ship_to = OrdersQuoteAddress(street = "Main St 1", zip = "8000")))
    ok("an order's lines travel as objects", quote is KumiResult.Ok && quote.value.total.units == 5L && quote.value.total.gifts == 1L && quote.value.zip == "8000", quote)
    // What comes back is what was sent, as values of the same types: an object inside an object, a list inside one, a field left out.
    ok("and come back as objects", quote is KumiResult.Ok && quote.value.lines == lines && quote.value.lines[0].gift?.message == "Hi \"you\"" && quote.value.lines[1].gift == null, quote)
    val broken = client.ordersQuote(OrdersQuoteInput(lines = listOf(OrdersQuoteLine(sku = "A", quantity = 2), OrdersQuoteLine(sku = "B", quantity = 0))))
    ok("a broken line is `INVALID`, with its place", broken is KumiResult.Failed && broken.error == OrdersQuoteError.INVALID && broken.failure.detail == "lines[1].quantity: must be at least 1", broken)

    println("kotlin: all 3 steps passed")
    exitProcess(0)
}
"#;

fn has(program: &str) -> bool {
    tool(program).arg("--version").output().is_ok_and(|o| o.status.success())
}

fn run_in(dir: &std::path::Path, program: &str, args: &[&str]) -> (bool, String) {
    let out = tool(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("run {program}: {e}"));
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn the_typed_clients_send_and_get_nested_values() {
    let dir = app("nested-clients", false);
    let binary = build_plain(&dir);
    let db = tmp("nested-clients.db");
    let s = Server::start(&binary, db.to_str().unwrap(), "nested-clients", &[]).unwrap();
    let out = tmp("nested-clients-out");
    std::fs::create_dir_all(&out).unwrap();
    let generate = |lang: &str, file: &str| {
        let (ok, said) = kumi(&dir, &["client", lang, "--out", out.to_str().unwrap()]);
        assert!(ok, "{said}");
        std::fs::read_to_string(out.join(file)).unwrap()
    };
    // Each declared type is a type of the client, named after its script.
    let ts = generate("ts", "client.ts");
    assert!(
        ts.contains("export interface OrdersQuoteLine {")
            && ts.contains("  gift?: OrdersQuoteGift | null;")
            && ts.contains("  tags: string[];")
            && ts.contains("  lines: OrdersQuoteLine[];")
            && ts.contains("  ship_to?: OrdersQuoteAddress;")
            && ts.contains("  total: OrdersQuoteTotal;")
            && ts.contains("export interface OrdersPlaceLine {"),
        "{ts}"
    );
    let swift = generate("swift", "Client.swift");
    assert!(
        swift.contains("public struct OrdersQuoteLine: Codable, Hashable, Sendable {")
            && swift.contains("public var gift: OrdersQuoteGift?")
            && swift.contains("public var lines: [OrdersQuoteLine]")
            && swift.contains("public var total: OrdersQuoteTotal"),
        "{swift}"
    );
    let kotlin = generate("kotlin", "Client.kt");
    assert!(
        kotlin.contains("interface KumiNested {")
            && kotlin.contains("data class OrdersQuoteLine(")
            && kotlin.contains("    val gift: OrdersQuoteGift? = null,")
            && kotlin.contains(") : KumiNested {")
            && kotlin.contains("lines = j.list(\"lines\").map { OrdersQuoteLine.fromJson(it) },")
            && kotlin.contains("    val lines: List<OrdersQuoteLine>"),
        "{kotlin}"
    );

    if has("bun") {
        std::fs::write(out.join("scenario.ts"), TS_SCENARIO).unwrap();
        std::fs::write(out.join("tsconfig.json"), r#"{ "compilerOptions": { "strict": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "lib": ["es2022", "dom"], "noUncheckedIndexedAccess": true, "exactOptionalPropertyTypes": true }, "files": ["client.ts", "scenario.ts"] }"#).unwrap();
        let checked = if run_in(&out, "bun", &["x", "--package", "typescript", "tsc", "--version"]).0 {
            let (ok, said) = run_in(&out, "bun", &["x", "--package", "typescript", "tsc", "-p", "."]);
            assert!(ok, "tsc does not accept the generated client and its scenario:\n{said}");
            "type-checked with tsc"
        } else {
            "NOT type-checked (tsc could not be had)"
        };
        let (ok, said) = run_in(&out, "bun", &["scenario.ts", &format!("http://{}", s.addr)]);
        assert!(ok && said.contains("typescript: all 3 steps passed"), "{said}");
        println!("nested: typescript: {checked}, 3 steps passed against the served app");
    } else {
        println!("skipped: bun not found (the TypeScript client's nested values were not sent)");
    }
    if cfg!(target_os = "macos") && has("swiftc") {
        std::fs::write(out.join("scenario.swift"), SWIFT_SCENARIO).unwrap();
        let (ok, said) = run_in(&out, "swiftc", &["-parse-as-library", "Client.swift", "scenario.swift", "-o", "scenario"]);
        assert!(ok, "swiftc does not compile the generated client and its scenario:\n{said}");
        let (ok, said) = run_in(&out, out.join("scenario").to_str().unwrap(), &[&format!("http://{}", s.addr)]);
        assert!(ok && said.contains("swift: all steps passed"), "{said}");
        println!("nested: swift: compiled with swiftc, 3 steps passed against the served app");
    } else {
        println!("skipped: swiftc not found (the Swift client's nested values were not compiled or sent)");
    }
    if let Some(kotlinc) = kotlin::Kotlinc::find(|p| tool(p)) {
        std::fs::write(out.join("Scenario.kt"), KOTLIN_SCENARIO).unwrap();
        let (ok, said) = kotlinc.compile(&out, &["Client.kt", "Scenario.kt"], "scenario.jar");
        assert!(ok, "kotlinc does not compile the generated client and its scenario without a warning:\n{said}");
        let (ok, said) = kotlinc.run(&out, "scenario.jar", &[&format!("http://{}", s.addr)]);
        assert!(ok && said.contains("kotlin: all 3 steps passed"), "{said}");
        println!("nested: kotlin: compiled with kotlinc {} (warnings are errors), 3 steps passed against the served app", kotlinc.version());
    } else {
        println!("{}", kotlin::Kotlinc::skipped("the Kotlin client was generated and holds the declared types; its nested values were NOT compiled or sent"));
    }
}

/// What an agent is told through `kumi mcp` about a script with nested values: the
/// structs of its types from `show`, the `nested` topic from `docs`, a misspelt field of an
/// example from `check`, and a passing `test`.
#[test]
fn the_mcp_tools_show_explain_check_and_test_nested_values() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"test-client","version":"1"}}"#;
    let dir = app("nested-mcp", false);
    let mut child = std::process::Command::new(kumi_bin())
        .args(["mcp", "--dir"])
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start kumi mcp");
    let (mut to, mut from) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
    let mut id = 0;
    // One tool call: its text, and whether the tool said it failed.
    let mut call = |tool: &str, arguments: &str| -> (String, bool) {
        id += 1;
        writeln!(to, r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{{META},"name":"{tool}","arguments":{{{arguments}}}}}}}"#)
            .and_then(|()| to.flush())
            .expect("write to kumi mcp");
        let mut line = String::new();
        from.read_line(&mut line).expect("read from kumi mcp");
        let answer = kumi_rt::json::parse(line.trim_end()).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"));
        let result = answer.get("result").unwrap_or_else(|| panic!("`{tool}` got no result: {line}"));
        let text = match result.get("content") {
            Some(kumi_rt::json::Json::Arr(content)) => content.first().and_then(|c| c.get("text")).and_then(|t| t.as_str()).unwrap_or_default().to_string(),
            _ => panic!("no content: {line}"),
        };
        (text, result.get("isError") == Some(&kumi_rt::json::Json::Bool(true)))
    };
    let (shown, failed) = call("show", r#""script":"orders/place""#);
    assert!(
        !failed
            && shown.contains("lines: Vec<Line>")
            && shown.contains("struct Line { sku: String, quantity: i64, note: Option<String>, tags: Vec<String>, gift: Option<Gift> }"),
        "{shown}"
    );
    let (topic, failed) = call("docs", r#""section":"nested""#);
    assert!(!failed && topic.contains("[types.Line]") && topic.contains("lines[2].quantity: must be at least 1") && topic.contains("cx.payload"), "{topic}");
    let (code, failed) = call("docs", r#""section":"E075""#);
    assert!(!failed && code.contains("a field its type does not have"), "{code}");
    let (tested, failed) = call("test", r#""filter":"orders""#);
    assert!(!failed && tested.contains("kumi test: ok"), "{tested}");
    // A misspelt field in an example is a problem the check names by its place.
    let spec = dir.join("scripts/orders/quote/spec.toml");
    std::fs::write(&spec, std::fs::read_to_string(&spec).unwrap().replace("{ sku = \"B\", quantity = 3 }", "{ sku = \"B\", quantity = 3, nots = \"x\" }"))
        .unwrap();
    let (checked, failed) = call("check", "");
    assert!(failed && checked.contains("E075") && checked.contains("`lines[1].nots` is not a field of type `Line`"), "{checked}");
    drop(to);
    assert!(child.wait().unwrap().success());
}
