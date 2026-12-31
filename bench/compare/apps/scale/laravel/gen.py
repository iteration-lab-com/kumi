#!/usr/bin/env python3
"""Write the Laravel implementation of the scale app (../SPEC.md): a namespace and a routes file per domain, a single-action controller with its test class per endpoint.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402


# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["routes/api.php", "routes/domains", "app/Http/Controllers/G*", "tests/Feature/G*", "scale.json"]
BUILD_OUTPUT = ["vendor", "storage", "bootstrap/cache", ".env", "php.ini", "public/frankenphp-worker.php", ".phpunit.result.cache", ".pint.cache", "*.db*"]


def names(e):
    """The namespace of the endpoint's domain and the stem of its class names: g00/s000 is G00 and S000."""
    return e.domain.capitalize(), e.name.capitalize()


def controller(e):
    domain, name = names(e)
    model, one, t = e.one.capitalize(), e.one, e.table
    marker = " // bench-edit" if e.n == 0 else ""
    models = "".join(f"use App\\Models\\{m};\n" for m in sorted([model, "LedgerEntry"]))  # in the order Pint wants imports
    return f'''<?php

namespace App\\Http\\Controllers\\{domain};

use App\\Http\\Controllers\\Controller;
{models}use Illuminate\\Http\\JsonResponse;
use Illuminate\\Http\\Request;
use Illuminate\\Support\\Facades\\DB;

class {name}Controller extends Controller
{{
    private const MIN_AMOUNT = {e.min};

    private const MAX_AMOUNT = {e.max};{marker}

    private const MAX_NOTE = {scale_gen.MAX_NOTE};

    /**
     * POST {e.path}/{{id}}: adjust a row in {t} and post the change to the ledger.
     */
    public function __invoke(Request $request, int $id): JsonResponse
    {{
        $change = $request->validate([
            'amount' => ['required', 'integer:strict', 'between:'.self::MIN_AMOUNT.','.self::MAX_AMOUNT],
            'note' => ['present', 'string', 'max:'.self::MAX_NOTE],
        ]);

        if ($change['amount'] === 0) {{
            return response()->json(['error' => 'zero_amount', 'message' => 'The change must not be zero.'], 422);
        }}

        return DB::transaction(function () use ($request, $change, $id) {{
            ${one} = {model}::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            ${one}->update(['amount' => ${one}->amount + $change['amount']]);
            LedgerEntry::create(['source' => '{t}', 'ref_id' => ${one}->id, 'amount' => $change['amount'], 'note' => $change['note']]);

            return response()->json(['id' => ${one}->id, 'total' => ${one}->amount, 'entries' => LedgerEntry::of(${one})->count()]);
        }});
    }}
}}
'''


def test(e):
    domain, name = names(e)
    model = e.one.capitalize()
    return f'''<?php

namespace Tests\\Feature\\{domain};

use App\\Models\\{model};
use Tests\\TestCase;

class {name}Test extends TestCase
{{
    public function test_adds_and_posts(): void
    {{
        $response = $this->postJson('{e.path}/1', ['amount' => 50, 'note' => 'a'], $this->as(7))->assertOk();

        $this->assertSame('{{"id":1,"total":150,"entries":1}}', $response->getContent());
        $this->assertSame(150, {model}::find(1)->amount);
    }}

    public function test_hides_other_owners(): void
    {{
        $this->postJson('{e.path}/2', ['amount' => 50, 'note' => 'a'], $this->as(7))->assertNotFound()->assertJsonPath('error', 'not_found');
    }}

    public function test_rejects_a_zero_change(): void
    {{
        $this->postJson('{e.path}/1', ['amount' => 0, 'note' => 'a'], $this->as(7))->assertUnprocessable()->assertJsonPath('error', 'zero_amount');
    }}
}}
'''


def routes(domains):
    requires = "".join(f"    require __DIR__.'/domains/{d}.php';\n" for d in domains)
    return f'''<?php

use App\\Http\\Middleware\\Actor;
use Illuminate\\Support\\Facades\\Route;

Route::get('/ping', fn () => response()->json(['ok' => true]));

Route::middleware(Actor::class)->group(function () {{
    // One file per domain in routes/domains/.
{requires}}});
'''


def domain_routes(domain, eps):
    uses = "".join(f"use App\\Http\\Controllers\\{names(e)[0]}\\{names(e)[1]}Controller;\n" for e in eps)
    posts = "".join(f"    Route::post('{e.name}/{{id}}', {names(e)[1]}Controller::class)->whereNumber('id');\n" for e in eps)
    return f'''<?php

{uses}use Illuminate\\Support\\Facades\\Route;

Route::prefix('{domain}')->group(function () {{
{posts}}});
'''


def generate(out, eps, per):
    domains = scale_gen.by_domain(eps)
    out.write("routes/api.php", routes(domains))
    for domain, own in domains.items():
        out.write(f"routes/domains/{domain}.php", domain_routes(domain, own))
        for e in own:
            folder, name = names(e)
            out.write(f"app/Http/Controllers/{folder}/{name}Controller.php", controller(e))
            out.write(f"tests/Feature/{folder}/{name}Test.php", test(e))
            out.edit(e, f"app/Http/Controllers/{folder}/{name}Controller.php", "MAX_AMOUNT =")
    out.manifest(eps, per, tests_per_endpoint=3)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
