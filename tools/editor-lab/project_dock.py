"""Exercise the native Project dock, saved capture, preview refresh and restart.

The only project writes here are to a new offline fixture owned by this script.
Use the marked media sample from outputs.py and an existing lab camera PNG.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from review_inputs import need, sample_file, save_silence


def events(path):
    rows = {}
    for line in path.read_text().splitlines():
        if line.startswith('MAGS_GRID '):
            event = dict(pair.split('=', 1) for pair in line.split()[1:])
            name = event.pop('before')
            need(name not in rows and event['offline'] == 'true', 'Duplicate event or attached Studio')
            rows[name] = event
    return rows


def check(out, local_lfs=False):
    trace = events(out / 'first.log')
    again = events(out / 'reopen.log')
    steps = ('still model orbit zoom pin open-model turn-model wire solid return-model favorite all again right play pause resume image replace '
             'changed review back close film start-film pause-film next previous scrub review-clip review-next review-seek review-return return-project play-click '
             'hide return close-film large small filters audio choose scene wrong finish')
    need(list(trace) == steps.split(), 'Incomplete Project run')
    need(list(again) == ['favorite', 'choose', 'unpin', 'finish'], 'Incomplete restart')
    need(trace['model']['media_tiles'] == ('3' if local_lfs else '4'),
         'Wrong number of decoded media thumbnails')
    need(trace['still']['saved'] == 'false' and all(trace[k]['saved'] == 'true'
         for k in trace if k != 'still'), 'Saved capture did not stay available')
    need(trace['orbit']['preview'] == 'mesh' and float(trace['zoom']['a']) > float(trace['orbit']['a'])
         and float(trace['pin']['b']) > float(trace['zoom']['b']), 'Orbit or zoom lost')
    need(trace['turn-model']['tab'] == 'Review' and trace['favorite']['tab'] == 'Home'
         and trace['turn-model']['yaw'] == trace['open-model']['a']
         and trace['turn-model']['zoom'] == trace['open-model']['b']
         and float(trace['return-model']['yaw']) > float(trace['turn-model']['yaw'])
         and trace['favorite']['a'] == trace['return-model']['yaw']
         and trace['favorite']['b'] == trace['return-model']['zoom'],
         'Model orbit or zoom lost on round trip through Review')
    need(trace['wire']['wire'] == 'false' and trace['solid']['wire'] == 'true'
         and trace['return-model']['wire'] == 'false', 'Wireframe toggle failed')
    need(trace['all']['only'] == 'true' and trace['all']['count'] == '1'
         and trace['again']['count'] == '7', 'Favorites did not isolate the model')
    for k, state in [('play', 0), ('pause', 1), ('resume', 2), ('image', 1), ('finish', 0)]:
        need(trace[k]['preview'] == 'audio' and float(trace[k]['b']) == state, f'Audio failed at {k}')
    need(trace['finish']['panel'] == 'Scene', 'Wrong-focus test was outside Scene')
    if local_lfs:
        need(trace['replace']['preview'] == 'note' and trace['changed']['media_tiles'] == '4',
             'Missing LFS notice or restored thumbnail')
    else:
        need(float(trace['replace']['a']) == 1280, 'Source image missing')
    need(trace['changed']['preview'] == 'image' and float(trace['changed']['a']) == 500,
         'External edit missing from dock')
    need(trace['back']['tab'] == 'Review' and trace['close']['tab'] == 'Home'
         and trace['close']['preview'] == 'image' and trace['film']['preview'] == 'none',
         'Review or escape lost its originating panel')
    for step in 'start-film pause-film next previous scrub review-clip review-next review-seek review-return return-project play-click hide return close-film'.split():
        need(trace[step]['preview'] == 'clip', f'Expected movie preview at {step}')
        playing = step in ('pause-film', 'hide')
        need(float(trace[step]['b']) == int(playing), f'Incorrect playback state at {step}')
    need(float(trace['start-film']['a']) == 0 and float(trace['pause-film']['a']) > 0,
         'Movie did not advance')
    paused = float(trace['next']['a'])
    need(float(trace['previous']['a']) == paused + 1 and float(trace['scrub']['a']) == paused,
         'Sample stepping lost the paused position')
    sought = float(trace['review-clip']['a'])
    need(22 <= sought <= 26, 'Scrub drag did not reach the last quarter')
    need(trace['review-next']['tab'] == 'Review' and int(trace['review-next']['review_frame']) == sought
         and int(trace['review-seek']['review_frame']) == sought + 1
         and int(trace['review-return']['review_frame']) == sought + 1
         and 5 <= int(trace['return-project']['review_frame']) <= 20
         and trace['play-click']['tab'] == 'Home'
         and float(trace['play-click']['a']) == int(trace['return-project']['review_frame']),
         'Selected sample was lost in the round trip through Review')
    need(trace['return']['panel'] == 'Console' and trace['close-film']['panel'] == 'Project'
         and trace['return']['a'] == trace['close-film']['a'] and trace['large']['preview'] == 'none',
         'Hidden sample ran or was lost on return')
    need(trace['small']['size'] == 'Large' and trace['filters']['size'] == 'Small',
         'Thumbnail density did not change')
    need(trace['choose']['filter'] == '3' and trace['choose']['count'] == '1',
         'Audio filter did not apply')
    need(again['favorite']['favorites'] == '1' and again['favorite']['size'] == 'Small'
         and again['unpin']['preview'] == 'mesh' and again['finish']['favorites'] == '0'
         and again['finish']['count'] == '0', 'Restart did not retain settings or unpin')
    print(f'Passed {len(trace)+len(again)} Project and restart observations in a disconnected GPUI window')


def stage_local_pointer(root, env, replacement):
    # Only the new lab folder is a repository. No remote or transport is allowed.
    name = 'Assets/01  Pier before.png'
    path = root / name
    git_env = dict(env, GIT_ALLOW_PROTOCOL='', GIT_TERMINAL_PROMPT='0',
                   GIT_CONFIG_COUNT='1', GIT_CONFIG_KEY_0='core.hooksPath',
                   GIT_CONFIG_VALUE_0=os.devnull)

    def git(*args, data=None):
        return subprocess.run(['git', *args], input=data, cwd=root, env=git_env, check=True,
                              stdout=subprocess.PIPE, timeout=15).stdout

    git('init', '--quiet', '--template=')
    git('lfs', 'install', '--local', '--skip-repo')
    (root / '.gitattributes').write_text('*.png filter=lfs diff=lfs merge=lfs -text\n')
    full = replacement.read_bytes()
    pointer = git('lfs', 'clean', '--', name, data=full)
    digest = hashlib.sha256(full).hexdigest()
    need(f'oid sha256:{digest}\nsize {len(full)}\n'.encode() in pointer, 'Invalid LFS object')
    path.write_bytes(pointer)
    git('add', '--', '.gitattributes', name)
    git('-c', 'user.name=Studio Lab', '-c', 'user.email=studio@example.invalid',
        'commit', '--quiet', '-m', 'Local preview fixture')
    need(git('show', f'HEAD:{name}') == pointer and path.read_bytes() == pointer,
         'LFS fixture must start as a pointer')

    def restore():
        git('lfs', 'checkout', '--', name)
        need(path.read_bytes() == full, 'Local LFS restore returned different content')
        print('Verified local LFS checkout against SHA-256', digest)

    return restore


def run(args):
    sample, out, binary = args.sample.resolve(), args.out.resolve(), args.binary.resolve()
    need(sys.platform == 'darwin' and binary.is_file(), 'Build the development Mac desktop first')
    need((sample / '.mags-disposable').is_file() and not (sample / 'ProjectSettings').exists(),
         'Use a marked, offline sample')
    out.mkdir()
    root = out / 'Project'
    assets = root / 'Assets'
    shots = root / 'Library/AgentBridge/shots'
    assets.mkdir(parents=True)
    shots.mkdir(parents=True)
    (root / '.mags-disposable').touch()
    shutil.copyfile(args.capture, shots / 'snapshot.png')
    for name in ['01  Pier before.png', '02  Beacon lit.png', '03  Lantern.glb',
                 '05  Lantern notes.md', '06  Pier playtest.mp4']:
        shutil.copyfile(sample_file(sample / 'Assets', name), assets / name)
    save_silence(assets / '04  Pier chime.wav', 12)
    (assets / '07 Remote.png').write_text(
        'version https://git-lfs.github.com/spec/v1\noid sha256:' + '0' * 64 + '\nsize 12582912\n')
    replacement = out / 'replacement.png'
    subprocess.run(['sips', '-Z', '500', assets / '02  Beacon lit.png', '--out', replacement],
                   check=True, stdout=subprocess.DEVNULL)

    def hashes():
        return {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in assets.iterdir()}

    expected = hashes()
    expected['01  Pier before.png'] = hashlib.sha256(replacement.read_bytes()).hexdigest()
    env = {k: v for k, v in os.environ.items() if not k.startswith(('MAGS_', 'STUDIO_', 'GIT_'))}
    env.update(HOME=str(out), XDG_CONFIG_HOME=str(out / 'prefs'), MAGS_EDITOR='1',
               MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM='1', MAGS_CHECK_INPUT='asset-dock',
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull)
    restore = stage_local_pointer(root, env, replacement) if args.local_lfs else None
    for name in ('first', 'reopen'):
        log = out / f'{name}.log'
        if name == 'reopen':
            env['MAGS_CHECK_FAVORITES'] = '1'
        with log.open('x') as stream:
            app = subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 75
                while app.poll() is None:
                    need(time.monotonic() < deadline, 'Project input timed out')
                    if replacement.exists() and 'MAGS_GRID before=replace ' in log.read_text():
                        if restore:
                            restore()
                            replacement.unlink()
                        else:
                            replacement.replace(assets / '01  Pier before.png')
                    time.sleep(.1)
                need(app.returncode == 0, 'Desktop exited unexpectedly')
            finally:
                if app.poll() is None:
                    app.terminate()
                    app.wait(timeout=10)
        need(expected == hashes(), 'Unexpected asset edit')
    check(out, args.local_lfs)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sample', type=Path)
    parser.add_argument('capture', type=Path)
    parser.add_argument('out', type=Path)
    parser.add_argument('--binary', type=Path, default=Path('target/debug/gamedev-studio'))
    parser.add_argument('--local-lfs', action='store_true',
                        help='Restore an indexed image from a local Git LFS object while selected')
    run(parser.parse_args())
