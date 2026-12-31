#!/usr/bin/env python3
"""The data every implementation of the content site (bench/compare/apps/content) starts from. Deterministic: same file every run.

usage: gen_seed.py > seed.sql     (plain INSERTs; valid for SQLite and Postgres)

50 authors, 40 tags, 2,000 articles, 6,000 article-tag pairs (3 tags per article).
Article n (1..2000):
  title         "<Adjective> <noun> notes, part <n>"; every 97th article instead has a title with characters
                that must be escaped: <Adjective> R&D <notes> "part <n>"
  title_key     the title in lower case (what the search compares)
  slug          "<adjective>-<noun>-notes-<n>", lower case
  author        ((n * 3) % 50) + 1, so every author has 40 articles
  tags          ((n * 7 + k) % 40) + 1 for k = 0, 13, 27: three different tags; every tag has 150 articles
  published_ms  T0 + n hours: a higher id is a newer article
  summary       one sentence of 24 to 35 words
  body          14 paragraphs of 5 to 8 sentences, separated by one empty line (two newline characters); about 6 KB of text
The words come from a fixed list through a small generator seeded with the article's number, so the
text is the same on every machine and every Python version.
"""
AUTHORS, TAGS, ARTICLES = 50, 40, 2000
T0 = 1_790_000_000_000
ADJECTIVES = "Amber Brisk Calm Dusty Early Faint Gentle Hollow Idle Jagged Keen Late Mellow Narrow Open Plain Quiet Rough Still Tidy Upper Vivid Warm Xeric Young Zonal".split()
NOUNS = "harbour meadow lantern orchard bridge compass garden ledger market mirror pencil quarry river saddle signal timber valley window anchor basket candle engine ferry".split()
TAG_NAMES = (
    "Architecture Bicycles Cartography Design Economics Farming Geology History Ideas Journeys Kitchens Language Music Navigation Oceans "
    "Photography Questions Railways Science Tools Urbanism Voyages Weather Xylography Yards Zoology Astronomy Books Climate Drawing "
    "Energy Forests Glass Housing Islands Jazz Knots Libraries Mountains Numbers"
).split()
FIRST = "Ada Ben Cleo Dan Eve Finn Gus Hana Ivo Jun".split()
LAST = "Archer Brook Castell Dunmore Ellery".split()
WORDS = (
    "the a of and to in that it was for on with as at by this from they we had not but what all were when there can an each which their "
    "time water people long day house work part place year back little only round man came show every good great where help through much before "
    "line right old mean same tell boy follow want also around form three small set put end does another well large must big even such because turn "
    "here why ask went men read need land different home move try kind hand picture again change off play spell air away animal page letter mother "
    "answer found study still learn should world high every near build self earth father head stand own page country school plant cover food sun four "
    "between state keep eye never last let thought city tree cross farm hard start might story saw far sea draw left late run while press close night real"
).split()


def generator(seed):
    state = [(seed * 2654435761 + 12345) & 0x7FFFFFFF]

    def below(n):
        state[0] = (state[0] * 1103515245 + 12345) & 0x7FFFFFFF
        return (state[0] >> 8) % n

    return below


def sentence(below, low, high):
    words = [WORDS[below(len(WORDS))] for _ in range(low + below(high - low + 1))]
    return words[0].capitalize() + " " + " ".join(words[1:]) + "."


def text(n):
    below = generator(n)
    summary = sentence(below, 24, 35)
    paragraphs = [" ".join(sentence(below, 8, 16) for _ in range(5 + below(4))) for _ in range(14)]
    if n % 97 == 0:  # text that must be escaped in HTML, in the body as well
        paragraphs[0] = 'Costs & benefits: 3 < 5 > 2, as "they" say. ' + paragraphs[0]
    return summary, "\n\n".join(paragraphs)


def quote(value):
    return "'" + value.replace("'", "''") + "'"


def rows(table, cols, values, chunk=200):
    for i in range(0, len(values), chunk):
        print(f"INSERT INTO {table} ({cols}) VALUES")
        print(",\n".join(values[i : i + chunk]) + ";")


def article_title(n):
    adjective, noun = ADJECTIVES[n % len(ADJECTIVES)], NOUNS[n % len(NOUNS)]
    title = f'{adjective} R&D <notes> "part {n}"' if n % 97 == 0 else f"{adjective} {noun} notes, part {n}"
    return title, f"{adjective}-{noun}-notes-{n}".lower()


authors = []
for a in range(1, AUTHORS + 1):
    below = generator(100_000 + a)
    authors.append(f"({a}, {quote(FIRST[(a - 1) % 10] + ' ' + LAST[(a - 1) // 10])}, {quote(sentence(below, 14, 22))})")
tags = [f"({t}, {quote(name.lower())}, {quote(name)})" for t, name in enumerate(TAG_NAMES, 1)]
articles, pairs = [], []
for n in range(1, ARTICLES + 1):
    title, slug = article_title(n)
    summary, body = text(n)
    articles.append(f"({n}, {quote(slug)}, {(n * 3) % AUTHORS + 1}, {quote(title)}, {quote(title.lower())}, {quote(summary)}, {quote(body)}, {T0 + n * 3_600_000})")
    pairs += [f"({(n * 7 + k) % TAGS + 1}, {n})" for k in (0, 13, 27)]

print("BEGIN;")
rows("authors", "id, name, bio", authors)
rows("tags", "id, slug, name", tags)
rows("articles", "id, slug, author_id, title, title_key, summary, body, published_ms", articles)
rows("article_tags", "tag_id, article_id", pairs, 500)
print("COMMIT;")
