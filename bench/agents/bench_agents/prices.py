"""Dollars from tokens, for tools that do not report what a run cost.

prices.json is the one place prices are kept, with the date they were read. A model that is not
in it has no computed cost: the report says "unknown" instead of guessing.
"""

import json
from pathlib import Path

FILE = Path(__file__).resolve().parent.parent / "prices.json"


def table():
    return json.loads(FILE.read_text())


def price_of(model):
    models = table()["models"]
    return models.get(model)


KINDS = ("input", "cached_input", "cache_write", "cache_write_1h", "output")


def _dollars(price, tokens):
    per = lambda kind, fallback=None: price.get(kind, price.get(fallback, 0) if fallback else 0)  # noqa: E731
    long_writes = tokens.get("cache_write_1h", 0)  # part of cache_write, at its own price
    return (
        tokens.get("input", 0) * per("input")
        + tokens.get("cached_input", 0) * per("cached_input", "input")
        + (tokens.get("cache_write", 0) - long_writes) * per("cache_write", "input")
        + long_writes * per("cache_write_1h", "cache_write")
        + tokens.get("output", 0) * per("output")
    ) / 1_000_000


def long_prompt_above(model):
    """The prompt length of one request above which the model has higher prices, or None."""
    price = price_of(model) or {}
    return (price.get("long_prompt") or {}).get("above_prompt_tokens")


def cost(model, tokens):
    """Dollars for a run's tokens, or None when the model has no price or the tokens are unknown."""
    price = price_of(model)
    if not price or not tokens:
        return None
    usd = _dollars(price, tokens)
    over = tokens.get("over_long_prompt")  # the part of the tokens that was in requests with a long prompt
    if over and price.get("long_prompt"):
        usd += _dollars(price["long_prompt"], over) - _dollars(price, over)
    return round(usd, 6)


def cost_of_run(model, tokens, by_model=None):
    """Dollars for one agent run at list prices. A tool that used more than one model says how much of
    each (`by_model`); every one of them needs a price, or the cost is unknown."""
    if by_model:
        parts = [cost(m, t) for m, t in by_model.items()]
        return None if any(p is None for p in parts) else round(sum(parts), 6)
    return cost(model, tokens)


def prior(model):
    """What one attempt is assumed to cost before any has been measured: from the table's typical attempt."""
    t = table()
    typical = t.get("typical_attempt_tokens", {})
    return cost(model, typical)
