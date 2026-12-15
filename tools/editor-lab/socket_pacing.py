"""Isolated local transport probe. No GPU, Editor, GPUI, project or image data."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import json
import math
import socket
import statistics
import tempfile
import time

SIZE = 1280 * 720 * 4 + 140
WARMUP = 3
COUNT = WARMUP + 32


def trial(send, receive):
    payload = bytes([83]) * SIZE
    with tempfile.TemporaryDirectory(prefix="mags-wire-", dir="/tmp") as tmp:
        path = str(Path(tmp) / "local")
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, socket.socket(
            socket.AF_UNIX, socket.SOCK_STREAM
        ) as sender:
            listener.bind(path)
            listener.listen(1)
            sender.settimeout(2)
            if send:
                sender.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, send)
            sender.connect(path)
            with closing(listener.accept()[0]) as reader:
                reader.settimeout(2)
                if receive:
                    reader.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, receive)
                actual = [
                    s.getsockopt(socket.SOL_SOCKET, opt)
                    for s, opt in ((sender, socket.SO_SNDBUF), (reader, socket.SO_RCVBUF))
                ]
                counts = []
                buffer = memoryview(bytearray(SIZE))

                def respond():
                    for _ in range(COUNT):
                        offset = calls = 0
                        while offset < SIZE:
                            n = reader.recv_into(buffer[offset:])
                            if not n:
                                raise EOFError
                            offset += n
                            calls += 1
                        if buffer[0] != 83 or buffer[-1] != 83:
                            raise ValueError("bad payload")
                        reader.sendall(b"k")
                        counts.append(calls)

                times = []
                with ThreadPoolExecutor(max_workers=1) as pool:
                    job = pool.submit(respond)
                    for _ in range(COUNT):
                        start = time.perf_counter()
                        sender.sendall(payload)
                        if sender.recv(1) != b"k":
                            raise EOFError("missing acknowledgement")
                        times.append(round(1000 * (time.perf_counter() - start), 3))
                    job.result(timeout=2)
                return actual, times[WARMUP:], counts[WARMUP:]


def main():
    trial_info = {}
    options = [(0, 0), (524288, 0), (0, 524288), (131072, 131072), (524288, 524288), (1048576, 1048576)]
    results = {pair: ([], []) for pair in options}
    for order in [options, list(reversed(options)), options[3:] + options[:3]]:
        for pair in order:
            actual, times, reads = trial(*pair)
            trial_info[pair] = actual
            t, n = results[pair]
            t.extend(times)
            n.extend(reads)

    def q(values, p):
        return sorted(values)[math.ceil(p * len(values)) - 1]

    for pair, (times, counts) in results.items():
        print(
            json.dumps(
                dict(
                    requested=pair,
                    actual=trial_info[pair],
                    frames=len(times),
                    median_ms=round(statistics.median(times), 3),
                    p95_ms=q(times, 0.95),
                    worst_ms=max(times),
                    median_reads=statistics.median(counts),
                )
            )
        )


if __name__ == "__main__":
    main()
