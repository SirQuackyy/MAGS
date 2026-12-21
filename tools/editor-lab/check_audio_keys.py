"""Validate native Review keystrokes against the audio player's actual clock."""
from pathlib import Path
import re
import sys
import wave


def require(condition, message):
    if not condition:
        raise ValueError(message)


ORDER = ('open first-left first-right sound play-key pause-key hold resume-key '
         'swap-left swap-right return outside finish').split()


def check_owner(trace):
    """Validate an uninterrupted active window and exactly one transition per Space."""
    rows = []
    last = 'startup'
    for line in trace.splitlines():
        if line == 'MAGS_AUDIO_BLUR':
            raise ValueError(f'Review window lost focus after {last}. Playback must stop on blur.')
        if line.startswith('MAGS_AUDIO_GUARD '):
            raise ValueError(line)
        if line.startswith('MAGS_AUDIO unavailable'):
            raise ValueError('Audio output unavailable')
        if line.startswith('MAGS_AUDIO_OWNER '):
            last = line.split('step=', 1)[-1].split(' ', 1)[0]
        if line.startswith(('MAGS_AUDIO_OWNER ', 'MAGS_AUDIO_ACTION ')):
            rows.append(line)
        if line.startswith('MAGS_PLAYHEAD before='):
            rows.append(line.split(' position=', 1)[0])
    expected = []
    for step in ORDER:
        expected.append(f'MAGS_AUDIO_OWNER step={step} active=true focused=true')
        expected.append(f'MAGS_PLAYHEAD before={step}')
        if step in ('play-key', 'pause-key', 'resume-key'):
            state = 2 if step == 'pause-key' else 1
            expected.append(f'MAGS_AUDIO_ACTION step={step} consumed=true kind=audio state={state}')
    require(rows == expected, 'Missing, duplicated or misrouted audio action or foreground evidence')


def check(trace):
    order = ORDER
    check_owner(trace)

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
    expected = min(pos['swap-left'], 5.)
    require(0. <= pos['swap-right'] <= 5. and abs(pos['swap-right'] - expected) < .2,
            'Version switch lost or exceeded the comparable cue')
    require(abs(pos['return'] - pos['swap-right']) < .001,
            'The stopped cue drifted on return to the original version')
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
