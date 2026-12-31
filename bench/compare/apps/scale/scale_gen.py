"""What the five generators of the scale app share: the list of endpoints for a size, and writing files.

Each `<framework>/gen.py` writes one implementation of SPEC.md:

    python3 <framework>/gen.py <out dir> [endpoints=300] [per_domain=25]

A generator writes the files that depend on the size, and copies the ones that do not (scripts,
configuration, lock files, shared code) from its own folder. Its own folder is the checked-in
sample: the same generator run with SAMPLE, so that its output can be read in review.
Nothing here reads a clock or a random number: the same arguments give the same bytes.
"""

import fnmatch
import json
import os
import shutil
import sys
from pathlib import Path

TABLES = ["invoices", "contracts", "customers", "products", "orders", "payments", "refunds", "subscriptions", "plans", "credits"]
SINGULAR = {"invoices": "invoice", "contracts": "contract", "customers": "customer", "products": "product", "orders": "order", "payments": "payment", "refunds": "refund", "subscriptions": "subscription", "plans": "plan", "credits": "credit"}
PER_DOMAIN = 25
SAMPLE = (6, 3)  # the checked-in sample: six endpoints in two domains
MAX_NOTE = 200
NEVER_COPIED = {"gen.py", "README.md", "__pycache__"}


class Endpoint:
    """Endpoint number n: `POST /<domain>/<name>/:id` on one of the ten tables, with its own limits."""

    def __init__(self, n, per):
        self.n = n
        self.name = f"s{n:03d}"
        self.domain = f"g{n // per:02d}"
        self.table = TABLES[n % len(TABLES)]
        self.one = SINGULAR[self.table]
        self.min = -(1000 + n)
        self.max = 100000 + n
        self.path = f"/{self.domain}/{self.name}"


def endpoints(n, per=PER_DOMAIN):
    return [Endpoint(i, per) for i in range(n)]


def by_domain(eps):
    """{domain: its endpoints}, in order."""
    out = {}
    for e in eps:
        out.setdefault(e.domain, []).append(e)
    return out


class Out:
    def __init__(self, folder):
        self.dir = Path(folder)
        self.edits = {}

    def write(self, rel, text, executable=False):
        path = self.dir / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        if executable:
            path.chmod(0o755)

    def edit(self, e, rel, line):
        """Where endpoint e keeps the constant the benchmark edits: the file, and text that only that line of it has."""
        self.edits[e.name] = {"domain": e.domain, "file": rel, "line": line}

    def manifest(self, eps, per, **more):
        """scale.json: what the harness must know about this copy of the app."""
        doc = {"endpoints": len(eps), "per_domain": per, "domains": list(by_domain(eps)), **more, "edits": self.edits}
        self.write("scale.json", json.dumps(doc, indent=1) + "\n")


def main(generate, here, generated, build_output):
    """The command line of a generator.

    `generated`: what the generator writes, as patterns relative to the app's folder (`scripts/g*`).
    `build_output`: what building, checking and testing leave behind, the same way.
    Everything else in the generator's own folder does not depend on the size and is copied.
    """
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        sys.exit(f"usage: {Path(sys.argv[0]).name} <out dir> [endpoints=300] [per_domain={PER_DOMAIN}]")
    out = Path(sys.argv[1]).resolve()
    n = int(sys.argv[2]) if len(sys.argv) > 2 else 300
    per = int(sys.argv[3]) if len(sys.argv) > 3 else PER_DOMAIN
    if not 1 <= n <= 1000 or per < 1:
        sys.exit("endpoints must be from 1 to 1000 and per_domain at least 1")
    here = Path(here).resolve()
    if out == here:
        if (n, per) != SAMPLE:
            sys.exit(f"{here} is the checked-in sample: it is written with {SAMPLE[0]} endpoints, {SAMPLE[1]} per domain")
        for path in [p for pattern in generated for p in here.glob(pattern)]:
            shutil.rmtree(path) if path.is_dir() else path.unlink()
    else:
        if out.exists() and any(out.iterdir()):
            sys.exit(f"{out} is not empty")
        copy_static(here, out, list(generated) + list(build_output))
    o = Out(out)
    generate(o, endpoints(n, per), per)
    print(f"{n} endpoints in {len(by_domain(endpoints(n, per)))} domains: {out}")


def static_files(here, left_out):
    """The files of a generator's folder that every size shares, relative, sorted."""
    here = Path(here)
    found = []
    for root, dirs, files in os.walk(here):
        rel = Path(root).relative_to(here)
        keep = lambda name: name not in NEVER_COPIED and not any(fnmatch.fnmatch(str(rel / name), pattern) for pattern in left_out)
        dirs[:] = sorted(d for d in dirs if keep(d))
        found += [str(rel / f) for f in sorted(files) if keep(f)]
    return sorted(found)


def copy_static(here, out, left_out):
    for rel in static_files(here, left_out):
        target = Path(out) / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(Path(here) / rel, target, follow_symlinks=False)
