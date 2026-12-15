"""Install read-only timing inputs in a marked lab from two local test stills."""
from pathlib import Path
import argparse
from shutil import copyfileobj

parser = argparse.ArgumentParser(description=__doc__)
for key in ['lab', 'approach', 'beacon']:
    parser.add_argument(key, type=Path)
args = parser.parse_args()
root = args.lab.resolve(strict=True)
if not (root / '.mags-disposable').is_file():
    parser.error('Use a disposable fixture')
for image in (args.approach, args.beacon):
    if not image.is_file() or image.is_symlink() or image.stat().st_size > 16 * 1024 * 1024:
        parser.error('Use two small local PNG files')
    with image.open('rb') as f:
        if f.read(8) != b'\x89PNG\r\n\x1a\n':
            parser.error('Expected PNG signature')
folder = root / 'Design' / 'cutscenes'
boards = folder / 'pier-lights' / 'storyboard'
script = folder / 'pier-lights.toml'
if folder.resolve() != folder or (folder / 'pier-lights').exists() or script.exists():
    parser.error('Destination linked or already in use')
boards.mkdir(parents=True, exist_ok=False)
for source, dest in [(args.approach, boards / 'approach.png'), (args.beacon, boards / 'beacon.png'),
                     (Path(__file__).with_name(script.name), script)]:
    with source.open('rb') as src, dest.open('xb') as out:
        copyfileobj(src, out)
print('Installed three shots. The last shot deliberately has no board.')
