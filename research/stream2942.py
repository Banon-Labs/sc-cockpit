"""Read the game's telemetry stream for a few seconds and describe its wire structure.

Read-only: calls only TelemetryStream with an empty request. Saves each frame that differs from
every earlier one to <out>/frames/NNNN.bin and prints the last frame as a flat list of leaves
(path, wire kind, value), decoded with stream2942_wire.
Usage: stream2942.py <out dir> [seconds]
"""
import hashlib
import sys
import time
from pathlib import Path

import grpc

from stream2942_wire import flatten

METHOD = "/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream"
out = Path(sys.argv[1])
secs = float(sys.argv[2]) if len(sys.argv) > 2 else 5
(out / "frames").mkdir(parents=True, exist_ok=True)

ch = grpc.insecure_channel("127.0.0.1:2942")
grpc.channel_ready_future(ch).result(timeout=5)
frames, seen, last, t0 = 0, set(), None, time.time()
try:
    for f in ch.unary_stream(METHOD)(b"", timeout=secs):
        frames += 1
        h = hashlib.sha256(f).digest()
        if h not in seen:
            (out / "frames" / f"{len(seen):04d}.bin").write_bytes(f)
            seen.add(h)
        last = f
except grpc.RpcError as e:
    if e.code() != grpc.StatusCode.DEADLINE_EXCEEDED:
        sys.exit(f"stream failed: {e.code()} {e.details()}")
dt = time.time() - t0
print(f"{frames} frames in {dt:.1f}s ({frames / dt:.1f}/s), {len(seen)} distinct")
if last is not None:
    print(f"last frame {len(last)} bytes:")
    for k, (kind, _, shown) in sorted(flatten(last).items()):
        print(f"{k}: {kind} {shown}")
