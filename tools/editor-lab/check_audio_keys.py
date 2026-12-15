"""Validate native Review keystrokes against the audio player's actual clock."""
from pathlib import Path
import re
import sys
import wave


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check(trace):
    order = ('open first-left first-right sound play-key pause-key hold resume-key '
             'swap-left swap-right return outside finish').split()

    def read(prefix):
        rows = re.findall(r'^MAGS_' + prefix + r' before=([\w-]+) (.+)$', trace, re.M)
        require([key for key, _ in rows] == order, f'Missing or duplicate {prefix} input')
        return {k: dict(f.split('=', 1) for f in data.split() if '=' in f) for k, data in rows}

    views = read('VARIANT')
    times = read('PLAYHEAD')
    pages = read('OUTPUT')
    require(all(v['offline'] == 'true' for v in views.values()), 'Live project in keyboard fixture')
    for s, current in [('first-left', False), ('first-right', True), ('sound', False)]:
        require(views[s]['kind'] == 'mesh' and (views[s]['current'] == 'true') == current,
                f'Wrong model version at {s}')
    for s, length, setting in [
        ('play-key', 10, 0), ('pause-key', 10, 1), ('hold', 10, 2), ('resume-key', 10, 2),
        ('swap-left', 10, 1), ('swap-right', 5, 0), ('return', 10, 0),
    ]:
        view = views[s]
        require(view['kind'] == 'audio' and float(view['value']) == length
                and float(view['setting']) == setting, f'Wrong transport at {s}')
        require(view['pair'] == 'true' and (view['current'] == 'true') == (length == 5),
                f'Wrong audio version at {s}')
    pos = {s: float(t['position']) for s, t in times.items()}
    require(pos['pause-key'] > .1, 'Audio decoder did not advance')
    require(abs(pos['hold'] - pos['resume-key']) < .06, 'Pause drifted')
    require(pos['swap-left'] > pos['resume-key'] + .1, 'Resume did not keep its position')
    require(pos['swap-right'] == pos['return'] == 0., 'Playhead survived version switch')
    for s in ('outside', 'finish'):
        require(pages[s]['tab'] == 'Home' and views[s]['kind'] == 'none' and pos[s] == 0.,
                'Space outside Review started playback')
    return pos


if __name__ == '__main__':
    lab = Path(sys.argv[1])
    for folder in ('Assets/_Project/Art/Models/pier', '_Staging/pier/models'):
        with wave.open(str(lab / 'Project' / folder / 'Lantern_sound.wav'), 'rb') as f:
            require(not any(f.readframes(f.getnframes())), 'Unexpected non-silent audio fixture')
    pos = check((lab / 'input.log').read_text())
    require((lab / 'before').read_bytes() == (lab / 'after').read_bytes(), 'Preview changed files')
    print('Native Space, pause, hold, resume, Left/Right switches, stop and inactive Scene focus passed')
    print('Decoder seconds', [pos[s] for s in ('pause-key','hold','resume-key','swap-left','swap-right')])
