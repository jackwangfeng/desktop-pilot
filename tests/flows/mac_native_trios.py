"""Frozen three-way test. Use a dedicated Mac test account with a zeroed Calculator."""
import hashlib
from itertools import permutations
import json
import os
from pathlib import Path
import random
import sys

ACTORS = ("old", "new", "ff")

def schedule():
    rng = random.Random(20261225115)
    cases = []
    for length in (1, 2, 3, 3, 3, 3):
        for order in permutations(ACTORS):
            number = "".join(rng.choice("123456789") for _ in range(length))
            cases.append((number, order))
    rng.shuffle(cases)
    return cases

def main(tag):
    import mac_apps as bench
    if not tag.isalnum() or not __debug__:
        raise ValueError("invalid invocation")
    current = bench.DP
    old = os.environ["BENCH_OLD"]
    os.environ.update(BENCH_REUSE="1", BENCH_RECEIPTS="1", BENCH_TRANSFER="1")
    paths = [__file__, bench.__file__, old, current, bench.FF, "./check", "./save"]
    paths += [Path(p).with_name("libpilot_host.dylib") for p in [old,current]]
    with open(tag+".sha","x") as f:
        json.dump({str(p):hashlib.sha256(Path(p).read_bytes()).hexdigest() for p in paths}, f)
    for i,(digits, order) in enumerate(schedule()):
        for actor in order:
            bench.DP = old if actor=="old" else current
            received = None
            for task in ["calc", "text"]:
                result=bench.run(task, "ff" if actor=="ff" else "dp", i, tag+actor, received, digits)
                result.update(actor=actor)
                print(json.dumps(result,ensure_ascii=False),flush=True)
                if not result["passed"]:
                    raise SystemExit("incomplete task, inspect the test window before proceeding")
                if task=="calc":
                    received=result["digit"]
                    if received!=digits:
                        raise SystemExit("source mismatch")

if __name__=="__main__":
    main(sys.argv[1])
