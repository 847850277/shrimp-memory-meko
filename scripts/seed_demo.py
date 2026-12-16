#!/usr/bin/env python3
"""Send only synthetic Codex Stop events through the real Hook binary to a local collector."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
from urllib.parse import urlsplit

TURNS = [
    ("architecture", "Define the Harbor checkout price cache contract. How do we isolate stores and handle missing prices?",
     "Use the key price:{store_id}:{sku}. Cache successful prices for exactly 90 seconds. Never cache a missing price or an upstream error. A zero price is valid. Treat an entry as stale when age_seconds >= 90. This is the design decision for the checkout adapter."),
    ("diagnosis", "Why does the Harbor price cache miss almost immediately after a successful lookup?",
     "The client interpreted 90 as milliseconds. The adapter now converts the 90-second TTL once to 90000 ms at the SDK boundary. A fake-clock test hit at 89999 ms and missed at 90000 ms. Missing prices bypass the cache. These checks ran locally. No production rollout was verified."),
    ("webhooks", "Prevent duplicate receipts when Harbor retries a payment webhook. Which identifier survives a retry?",
     "Deduplicate by the pair (store_id, event_id) for 24 hours. A retry gets a fresh delivery_id, so it cannot identify the event. Reserve the pair before enqueueing a receipt and release it if enqueueing fails. A replay should return HTTP 200 with no second receipt. This is an agreed design, still awaiting integration tests.")
]

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin', default='target/release/meko-bin')
    parser.add_argument('--turn', choices=[t[0] for t in TURNS]+['all'], default='all')
    args = parser.parse_args()
    url = os.getenv('SHRIMP_SERVER_URL', 'http://127.0.0.1:8090')
    if urlsplit(url).hostname not in ('127.0.0.1', 'localhost'):
        parser.error('Use a local collector pointed at a dedicated demo datapack.')
    with tempfile.TemporaryDirectory() as temp:
        env = {k: os.environ[k] for k in ('PATH','INGEST_TOKEN') if k in os.environ}
        env.update(SHRIMP_SERVER_URL=url, SHRIMP_SPOOL=temp, SHRIMP_PROJECT='harbor-checkout',
                   CODEX_HOME=temp)
        for turn, request, response in TURNS:
            if args.turn not in (turn,'all'):
                continue
            event = dict(session_id='harbor-design-v1', turn_id=turn, request=request,
                         last_assistant_message=response)
            subprocess.run([args.bin, '--no-config', 'codex-stop'], env=env, input=json.dumps(event),
                           text=True, check=True)
            subprocess.run([args.bin, '--no-config', 'flush'], env=env, check=True)
            print('Submitted',turn)
        if len(list(Path(temp).glob('*.done'))) != (len(TURNS) if args.turn=='all' else 1):
            raise SystemExit('Missing capture acknowledgements')
if __name__ == '__main__':
    main()
