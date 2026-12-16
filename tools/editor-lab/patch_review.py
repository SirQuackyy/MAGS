"""Exercise merge preview controls inside a disconnected GPUI window on macOS."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

from review_inputs import need


def verify(log):
    trace = log.read_text().splitlines()
    events = [line for line in trace if line.startswith('MAGS_PATCH before=')]
    filters = [line for line in trace if line.startswith('MAGS_FILTER ')]
    expected = [
        'Next', 'Previous', 'Changes only', 'Full patch', 'Find file', 'Type',
        'Show all files', 'Find file', 'Type', 'Escape', 'Finish',
    ]
    need(len(events) == len(filters) == len(expected), 'Incomplete native replay')
    for i, step in enumerate(expected):
        page = int(i == 1)
        changed = str(i == 3).lower()
        opened = str(i in (5, 6, 8, 9)).lower()
        selected = str(i in (6, 9)).lower()
        need(events[i] == f'MAGS_PATCH before="{step}" page={page} changes={changed} '
             'scene=true confirm=false', f'Wrong preview, focus or confirmation before {step}')
        need(filters[i] == f'MAGS_FILTER open={opened} selected={selected}',
             f'File search failed before {step}')
    need(trace.count('MAGS_PATCH seeded inert confirmation') == 4,
         'Pending confirmation reset was not exercised')


def run(args):
    binary = args.binary.resolve(strict=True)
    image = args.capture.resolve(strict=True)
    need(sys.platform == 'darwin' and image.is_file() and image.suffix.lower() == '.png'
         and 0 < image.stat().st_size <= 16 * 1024 * 1024, 'Use a small lab capture on macOS')
    out = args.output.resolve()
    out.mkdir()
    lab = out / 'Project'
    photos = lab / 'Library/AgentBridge/shots'
    photos.mkdir(parents=True)
    (lab / 'Assets').mkdir()
    (lab / '.mags-disposable').touch()
    shutil.copy2(image, photos / 'saved.png')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('MAGS_', 'STUDIO_', 'GIT_'))}
    env.update(HOME=str(out), XDG_CONFIG_HOME=str(out / 'preferences'),
               MAGS_EDITOR='1', MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM='1',
               MAGS_EDITOR_START='merge-preview', MAGS_CHECK_INPUT='merge-preview',
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull)
    log = out / 'input.log'
    with log.open('x') as handle:
        subprocess.run([binary], env=env, cwd=out, check=True, stdout=handle,
                       stderr=subprocess.STDOUT, timeout=45)
    verify(log)
    print('Passed 11 native merge preview states with saved Scene and no connected approvals.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('capture', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--binary', type=Path, required=True)
    run(parser.parse_args())
