"""Sample an owned GPUI process and a marked Editor. Never quit Unity."""
import argparse, json, os, pathlib, subprocess, time, math
from probe import call
parser=argparse.ArgumentParser()
parser.add_argument('project',type=pathlib.Path)
parser.add_argument('desktop',type=pathlib.Path)
parser.add_argument('--seconds',type=int,default=1200)
args=parser.parse_args()
lab=args.project.resolve(strict=True)
assert (lab/'.mags-disposable').is_file()
ping=call(lab,'ping',{})
assert not call(lab,'play_mode',dict(action='status'))['isPlaying']
epoch=ping['epoch']
root=lab.parent
home=root/'soak-home'
home.mkdir(mode=0o700,exist_ok=True)
env=dict(os.environ,HOME=str(home),XDG_CONFIG_HOME=str(home/'config'),MAGS_EDITOR='1',MAGS_EDITOR_LAB=str(lab))
for k in ['MAGS_CHECK_INPUT','MAGS_DISABLE_STREAM','MAGS_CHECK_MODULES','MAGS_CHECK_DRAW']:
    env.pop(k,None)
def rss(pid):
    return int(subprocess.check_output(['ps','-o','rss=','-p',str(pid)]))
def stats(samples):
    if not samples: return {}
    return dict(frames=len(samples),p95_age_ms=sorted(x[1] for x in samples)[math.ceil(.95*len(samples))-1],
                skipped=sum(max(0,b[0]-a[0]-1) for a,b in zip(samples,samples[1:])),
                max_gap_ms=max([b[2]-a[2] for a,b in zip(samples,samples[1:])] or [0]))
path=root/'soak-frames.log'
with path.open('w') as log:
    proc=subprocess.Popen([str(args.desktop.resolve(strict=True))],env=env,stdout=log,stderr=subprocess.STDOUT)
    all_frames=[]
    try:
        begin=time.monotonic()
        with path.open() as trace:
            while proc.poll() is None:
                elapsed=time.monotonic()-begin
                if elapsed>=args.seconds:break
                time.sleep(min(15,args.seconds-elapsed))
                update=[]
                for row in trace:
                    if not row.startswith("MAGS_FRAME "): continue
                    seq,age,stamp=map(int,row.split()[1:])
                    if all_frames and seq==all_frames[-1][0]:continue
                    update.append((seq,age,stamp))
                    all_frames.append(update[-1])
                pulse=json.loads((lab/'Library/AgentBridge/heartbeat.json').read_text())
                assert pulse['pid']==ping['pid'] and not pulse['isPlaying']
                assert pathlib.Path(pulse['projectPath']).resolve()==lab
                print(json.dumps(dict(elapsed_s=round(time.monotonic()-begin,1),gpui_kib=rss(proc.pid),
                                      unity_kib=rss(ping['pid']),**stats(update))),flush=True)
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)
    elapsed=time.monotonic()-begin
    print(json.dumps(dict(total_s=round(elapsed,1),unique_fps=round(len(all_frames)/elapsed,2),**stats(all_frames))),flush=True)
    assert elapsed>=args.seconds and all_frames
    assert call(lab,'ping',{})['epoch']==epoch
