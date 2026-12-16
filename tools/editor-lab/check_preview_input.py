"""Read local GPUI traces. Fail on missing, reordered or unsafe input results."""
import argparse
from pathlib import Path
import re


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def sequence(log, pattern):
    rows = re.findall(pattern, log, re.M)
    require(rows, "No matching input records")
    return rows


def timing(log):
    rows = sequence(log, r'^MAGS_TIMING before=([\w-]+) tab=(\w+) state=\((\d+), (\d+), (\w+), (\w+)\) palette=(\w+) dirty=false unityPlay=false$')
    require([r[0] for r in rows] == "ctrl-1 ctrl-6 left right right left space wait space right jump-shot left ctrl-k space escape ctrl-1 space finish".split(), "Unexpected Timeline sequence, dirty scene or Unity Play")
    require([int(r[2]) for r in rows[2:7]] == [0, 0, 1, 2, 1], "Frame navigation")
    require(rows[7][3:6] == ('1', 'true', 'true') and rows[9][4] == 'false', "Playback did not cross the cut and pause")
    require(int(rows[10][2]) == int(rows[9][2]) + 1, "Expected a single step after pause")
    require(rows[11][2:6] == ('222', '2', 'false', 'false'), "Missing board must not retain an old image")
    require(all(r[2:6] == ('221', '1', 'false', 'true') for r in rows[12:]), "Reverse cut or focus guard")
    require(rows[13][6] == 'true' and rows[-1][1] == 'Home', "Palette and Home contexts")


def music(log):
    rows = sequence(log, r'^MAGS_MIX before=([\w-]+) tab=(\w+) mute=(\w+) solo=(\w+) intensity=([0-9.]+) palette=(\w+)$')
    require([r[0] for r in rows] == "m focus m s up right down left s m ctrl-k m escape ctrl-1 s finish".split(), "Unexpected Music sequence")
    require([r[2:4] for r in rows] == [('false','false')]*3 + [('true','false')] + [('true','true')]*5 + [('true','false')] + [('false','false')]*6, "Mute, solo or focus guard")
    require([int(round(float(r[4])*100)) for r in rows] == [50]*5 + [55,60,55] + [50]*8, "Intensity deltas")
    require(rows[11][5] == 'true' and rows[-1][1] == 'Home', "Music focus test incomplete")


def child(log):
    receipts = sequence(log, r'^MAGS_RECEIPT "(createChild|undo)" ok=(\w+)')
    require(receipts == [('createChild','true'),('undo','true')]*2, "Child creation, Undo or wrong-panel guard")
    require(len(re.findall(r'^MAGS_PANEL step=undo-child .*selected="GameObject" rows=48 dirty=true',log,re.M))==2, "Expected one new child each time")
    guards = sequence(log, r'^MAGS_PANEL step=(cmd-shift-n|ctrl-shift-n|ctrl-1) tab=Home panel=(Project|Inspector) .*selected="Pier Lantern" rows=47 dirty=false')
    require(guards == [('cmd-shift-n', 'Project'), ('ctrl-shift-n', 'Inspector'),
                       ('cmd-shift-n', 'Inspector'), ('ctrl-1', 'Inspector')],
            "Expected clean Project and Inspector guards on the selected lantern")
    require(re.search(r'^MAGS_PANEL step=finish .*panel=Scene .*selected="Pier Lantern" rows=47 dirty=false',log,re.M), "Final Unity state")


def movie(log):
    rows = sequence(log, r'^MAGS_MOVIE before=(\w+) samples=(\d+) frame=(\d+) .*playing=(\w+) blocked=false$')
    require([r[0] for r in rows] == "open movie seek play pause next end left right space space return finish".split(), "Unexpected movie sequence or decoder error")
    require(int(rows[7][1]) > 2 and int(rows[8][2])+1 == int(rows[7][2]) == int(rows[9][2]), "Sample stepping")
    require([r[3] for r in rows[9:12]] == ['false','true','false'], "Preview toggle")
    require(rows[-1][1] == '0', "Decoder was not released on exit")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    checks = [timing, music, child, movie]
    for check in checks:
        parser.add_argument('--'+check.__name__, type=Path, required=True)
    args = parser.parse_args()
    for check in checks:
        log = getattr(args,check.__name__).read_text()
        require(not re.search(r'MAGS_INPUT_(GUARD|TIMEOUT)|panicked',log), "Harness failed")
        check(log)
        print(check.__name__, 'passed')
