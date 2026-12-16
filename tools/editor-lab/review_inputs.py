"""Run isolated native Review keyboard, media and receipt inputs on a Mac.

Use a development build with debug assertions and the marked pier sample.
The target directory must be new. No input is injected outside MAGS.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import wave

HERE = Path(__file__).resolve().parent
MODELS = Path('_Staging/pier/models')
ART = Path('Assets/_Project/Art/Models/pier')


def need(value, message):
    if not value:
        raise ValueError(message)


def sample_file(base, name):
    f = base / name
    need(f.resolve() == f and f.is_file() and f.stat().st_size < 32 * 1024 * 1024, 'Invalid lab asset')
    return f


def save_silence(path, seconds):
    with path.open('xb') as handle, wave.open(handle, 'wb') as w:
        w.setparams((1, 2, 24000, 0, 'NONE', 'dry run'))
        w.writeframes(bytes(int(48000 * seconds)))


def prepare(sample, root, keys):
    source = sample.resolve()
    need((source / '.mags-disposable').is_file() and not (source / 'ProjectSettings').exists(),
         'Use a marked, disconnected preview sample')
    root.mkdir()
    (root / '.mags-disposable').touch()
    staging = root / MODELS
    current = root / ART
    staging.mkdir(parents=True)
    current.mkdir(parents=True)
    for file in ('Lantern.glb', 'Lantern_reference.png'):
        shutil.copyfile(sample_file(source, MODELS / file), staging / file)
    shutil.copyfile(sample_file(source, 'Assets/01  Pier before.png'), current / 'Lantern_reference.png')
    data = (staging / 'Lantern.glb').read_bytes()
    need(data[:4] == b'glTF' and data[16:20] == b'JSON', 'Expected the pier GLB')
    size = struct.unpack_from('<I', data, 12)[0]
    scene = json.loads(data[20:20 + size])
    need(len(scene['nodes']) == 1 and 'scale' not in scene['nodes'][0], 'Use the single-mesh lantern')
    scene['nodes'][0]['scale'] = [1.45, .68, 1.45]
    body = json.dumps(scene, separators=(',', ':')).encode()
    body += b' ' * (-len(body) % 4)
    tail = data[20 + size:]
    (current / 'Lantern.glb').write_bytes(data[:8] + struct.pack('<II', 20 + len(body) + len(tail),
                                                               len(body)) + b'JSON' + body + tail)
    if keys:
        save_silence(staging / 'Lantern_sound.wav', 10)
    else:
        shutil.copyfile(sample_file(source, MODELS / 'Lantern_sound.wav'), staging / 'Lantern_sound.wav')
    save_silence(current / 'Lantern_sound.wav', 5 if keys else .7)


def fingerprint(root):
    def lines():
        for folder in ('Assets', '_Staging'):
            for name in sorted((root / folder).rglob('*')):
                need(not name.is_symlink(), 'Linked asset in lab')
                if name.is_file():
                    yield hashlib.sha256(name.read_bytes()).hexdigest() + '  ' + name.relative_to(root).as_posix()
    return '\n'.join(lines()) + '\n'


def run(args, case):
    out = args.out.resolve() / case
    out.mkdir()
    root = out / 'Project'
    env = {k: v for k, v in os.environ.items() if not k.startswith(('MAGS_', 'GIT_', 'STUDIO_'))}
    env.update(HOME=str(out), XDG_CONFIG_HOME=str(out / 'preferences'),
               MAGS_EDITOR_LAB=str(root), MAGS_EDITOR='1', MAGS_REVIEW_FIXTURE='1',
               MAGS_DISABLE_STREAM='1', MAGS_CHECK_INPUT='outputs',
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1')
    if os.environ.get("MAGS_CHECK_DRAW") == "1":
        env["MAGS_CHECK_DRAW"] = "1"
    if case == 'receipt':
        subprocess.run([args.receipt.resolve(), args.sample.resolve(), root], env=env, cwd=out, check=True)
        env['MAGS_CHECK_RECEIPT'] = '1'
    else:
        prepare(args.sample, root, case == 'audio_keys')
        env['MAGS_CHECK_VARIANTS'] = '1'
        if case == 'audio_keys':
            env['MAGS_CHECK_AUDIO_KEYS'] = '1'
    (out / 'before').write_text(fingerprint(root))
    with (out / 'input.log').open('x') as log:
        subprocess.run([args.binary.resolve()], env=env, cwd=out, check=True, timeout=80,
                       stdout=log, stderr=subprocess.STDOUT)
    (out / 'after').write_text(fingerprint(root))
    subprocess.run([sys.executable, HERE / f'check_{case}.py', out], env=env, check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sample', type=Path)
    parser.add_argument('out', type=Path)
    parser.add_argument('--binary', type=Path, default=Path('target/debug/gamedev-studio'))
    parser.add_argument('--receipt', type=Path, default=Path('target/debug/examples/review_receipt_lab'))
    cfg = parser.parse_args()
    need(sys.platform == 'darwin' and cfg.binary.is_file() and cfg.receipt.is_file(),
         'Build the Mac desktop and the review_receipt_lab example first')
    cfg.out.mkdir()
    for kind in ('audio_keys', 'variants', 'receipt'):
        run(cfg, kind)
