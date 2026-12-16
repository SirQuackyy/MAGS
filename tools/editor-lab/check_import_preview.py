"""Verify offline Project navigation and staged comparisons from an isolated Mac GPUI trace."""
from pathlib import Path
import re
import sys


def check(trace):
    def require(ok, message):
        if not ok:
            raise ValueError(message)

    def events(prefix):
        lines = re.findall(r'^MAGS_' + prefix + r' before=(\w+) (.+)$', trace, re.M)
        require(len({s for s, _ in lines}) == len(lines), f"duplicate {prefix} event")
        return dict(lines)

    steps = ("folders project all refresh open attach current proposed wipe divider "
             "sound image back pointer return finish").split()
    panels = events('ASSETS')
    outputs = events('OUTPUT')
    comparisons = events('COMPARISON')
    require(list(outputs) == steps == list(panels), 'incomplete input run')
    require(all('offline=true' in v for v in panels.values()), 'live Editor in offline lab')
    for step, expected in [('folders', '8 folder=0'), ('project', '7 folder=1'),
                           ('all', '0 folder=2'), ('refresh', '8 folder=0'), ('open', '8 folder=0')]:
        require('files=8 visible=' + expected in panels[step], f'wrong folder at {step}')
    for step in ('attach', 'pointer'):
        require('selected=Some("Lantern.glb") ready=true' in outputs[step], 'wrong primary')
    require(all('count=3 can_decide=false' in d for d in comparisons.values()), 'unsafe fixture')
    require('selected=Some("Lantern_sound.wav") ready=true' in outputs['image'], 'audio missing')
    for step, split in [('current', .5), ('proposed', 1.), ('wipe', 0.), ('divider', .5),
                        ('sound', .33), ('back', .5)]:
        require('selected=Some("Lantern_reference.png") ready=true' in outputs[step]
                and 'action=Replace wipe=true' in comparisons.get(step, '')
                and f'split={split:.2f}' in outputs[step], f'wrong comparison at {step}')
    require('lfs=true' in panels['return'] and 'ready=false' in outputs['return']
            and 'review=None' in outputs['return'], 'pointer treated as a local asset')
    require('tab=Home' in outputs['finish'], 'did not return to Scene')


if __name__ == '__main__':
    trace = Path(sys.argv[1]).read_text()
    check(trace)
    if "--pixels" in sys.argv[2:]:
        from PIL import Image
        root = Path(sys.argv[1]).parent / "Project"
        images = {"Current": root / "Assets/_Project/Art/Models/pier/Lantern_reference.png",
                  "Proposed": root / "_Staging/pier/models/Lantern_reference.png"}
        seen = set()
        for side, x, y, color, alpha in re.findall(
                r"^MAGS_PIXEL (Current|Proposed)  ·  (\d+), (\d+)  ·  #([0-9A-F]{6})  ·  A (\d+)$", trace, re.M):
            with Image.open(images[side]) as image:
                actual = image.convert("RGBA").getpixel((int(x), int(y)))
            if actual != (*bytes.fromhex(color), int(alpha)):
                raise ValueError(f"{side} RGBA mismatch at {x}, {y}")
            seen.add(side)
        if seen != set(images):
            raise ValueError("Missing hover evidence for both sides of the wipe")
        print("Current and proposed pixels match the corresponding PNG files")
    print('Offline folders, review set, wipe, sound, pointer and return passed')
