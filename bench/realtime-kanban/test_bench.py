"""Regression cases for the timing boundary in bench.py."""

import queue
import time
import unittest

from bench import move_latency_ms


class MoveLatency(unittest.TestCase):
    def test_only_the_requested_move_on_the_same_card_counts(self):
        sent = time.monotonic()
        old = '<article data-card-id="1" data-column-id="2" data-version="3">'
        other = '<article data-card-id="2" data-column-id="2" data-version="4">'
        current = '<article\n data-card-id="1"\n data-column-id="2"\n data-version="4">'
        for kind in ("html", "patch"):
            with self.subTest(kind=kind):
                events = queue.Queue()
                events.put((sent - 0.1, kind, current))
                events.put((sent, "ping", current))
                events.put((sent, kind, old + other))
                events.put((sent, kind, current.replace('column-id="2"', 'column-id="3"')))
                events.put((sent + 0.002, kind, current))
                self.assertAlmostEqual(move_latency_ms(events, sent, 1, 2, 4), 2.0, places=4)
