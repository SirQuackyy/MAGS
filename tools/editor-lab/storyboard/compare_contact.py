"""Read only the two local receipt folders. Never connect to Unity or submit a job."""
import argparse
import hashlib
import io
import json
from pathlib import Path

from PIL import Image, ImageChops


def need(ok, msg):
    if not ok:
        raise ValueError(msg)


def read(path):
    need(path.is_file() and not path.is_symlink() and path.stat().st_size <= 8 * 1024 * 1024,
         "Expected a regular local receipt")
    return path.read_bytes()


def pixels(before, after):
    def open_image(raw):
        with Image.open(io.BytesIO(raw)) as source:
            need(source.format == "PNG" and source.size == (1304, 376), "Unexpected North Pier sheet")
            return source.convert("RGBA")

    a, b = open_image(before), open_image(after)
    diff = ImageChops.difference(a, b)
    mask = diff.getchannel(0)
    for c in range(1, 4):
        mask = ImageChops.lighter(mask, diff.getchannel(c))
    count = a.width * a.height
    return dict(changedPixels=count - mask.histogram()[0], pixels=count, bounds=mask.getbbox(),
                exactPng=before == after, originalSha256=hashlib.sha256(before).hexdigest(),
                reopenedSha256=hashlib.sha256(after).hexdigest())


def compare(fresh, reopened):
    def get(directory, name):
        return json.loads(read(directory / (name + ".json")))

    need(fresh.resolve() != reopened.resolve(), "Use two distinct captures")
    first, second = [get(d, "snapshot") for d in (fresh, reopened)]
    need(first.get("epoch") and second.get("epoch") and first["epoch"] != second["epoch"],
         "The Editor session did not change")
    need(first.get("rows") and first["rows"] == second.get("rows"), "Hierarchy changed")
    identities = get(fresh, "identity")
    need(identities and identities == get(reopened, "identity"), "File identities changed")
    build = get(fresh, "result-4")
    need(build.get("saved") is True and build.get("planVerified") is True
         and build.get("shots") == 2 and build.get("scene") == "Assets/North Pier.unity"
         and build.get("root") and build.get("timeline") in identities
         and len(build.get("planSha256", "")) == 64, "Incomplete build receipt")
    need(not (reopened / "request-4.json").exists(), "Reopened comparison contains a build")
    samples = [("approach", 1.2), ("beacon", 3.9)]
    for d, state in ((fresh, first), (reopened, second)):
        need(state.get("dirty") is False and state.get("activeScene") == build["scene"],
             "Expected the clean North Pier scene")
        reply = get(d, "result-5")
        need(reply.get("planVerified") is True and all(reply.get(k) == build[k]
             for k in ("planSha256", "scene", "timeline", "root")), "Preview identity changed")
        need((reply.get("width"), reply.get("height")) == (640, 360)
             and [(f.get("shot"), f.get("t")) for f in reply.get("frames", [])] == samples
             and all(f.get("camera") and not f.get("error") for f in reply["frames"]),
             "Wrong camera samples")
    return dict(rows=len(first["rows"]), files=len(identities), **pixels(
        read(fresh / "contact.png"), read(reopened / "contact.png")))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fresh", type=Path)
    parser.add_argument("reopened", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.fresh, args.reopened)))
