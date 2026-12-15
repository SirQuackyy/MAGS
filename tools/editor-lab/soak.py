"""Sample an owned GPUI process and a marked Editor. Never quit Unity."""
import argparse, json, os, pathlib, subprocess, time, math
from probe import call
parser=argparse.ArgumentParser()
parser.add_argument('project',type=pathlib.Path)
parser.add_argument('desktop',type=pathlib.Path)
parser.add_argument('--seconds',type=int,default=1200)
parser.add_argument('--trace', type=pathlib.Path, help="Exclusive, new frame log")
parser.add_argument('--observer', type=pathlib.Path, help="Compiled visibility.swift helper")
parser.add_argument('--interval', type=float, default=15)
parser.add_argument('--limit-mib',type=int,default=768, help="Stop an unexpectedly growing desktop")
parser.add_argument("--tool",choices=["materials","storyboard","lighting","review"],
                    help="Open the observed camera beside a specific panel in this marked lab")
args=parser.parse_args()
if args.seconds<1 or args.interval<1 or args.limit_mib<1: parser.error("positive durations and memory cap required")
lab=args.project.resolve(strict=True)
assert (lab/'.mags-disposable').is_file()
ping=call(lab,'ping',{})
assert not call(lab,'play_mode',dict(action='status'))['isPlaying']
epoch=ping['epoch']
root=lab.parent
state=call(lab,'editor_objects',dict(action='status',editorEpoch=epoch))
assert not state['dirty'] and state['activeScene']=='Assets/North Pier.unity'
home=root/'soak-home'
home.mkdir(mode=0o700,exist_ok=True)
env=dict(os.environ,HOME=str(home),XDG_CONFIG_HOME=str(home/'config'),MAGS_EDITOR='1',MAGS_EDITOR_LAB=str(lab),MAGS_TRACE_STREAM='1')
for k in ['MAGS_CHECK_INPUT','MAGS_DISABLE_STREAM','MAGS_CHECK_MODULES','MAGS_CHECK_DRAW','MAGS_EDITOR_START','MAGS_REVIEW_FIXTURE']:
    env.pop(k,None)
if args.tool:
    env['MAGS_EDITOR_START']=args.tool
def rss(pid):
    return int(subprocess.check_output(['ps','-o','rss=','-p',str(pid)]))
def stats(samples):
    if not samples: return dict(frames=0)
    return dict(frames=len(samples),p95_age_ms=sorted(x[1] for x in samples)[math.ceil(.95*len(samples))-1],
                skipped=sum(max(0,b[0]-a[0]-1) for a,b in zip(samples,samples[1:])),
                max_gap_ms=max([b[2]-a[2] for a,b in zip(samples,samples[1:])] or [0]))
path=args.trace or root/'soak-frames.log'
peak=0
pre_paint=time.time_ns()//1_000_000
with path.open('x') as log:
    proc=subprocess.Popen([str(args.desktop.resolve(strict=True))],env=env,stdout=log,stderr=subprocess.STDOUT)
    all_frames=[]
    try:
        begin=time.monotonic()
        with path.open() as trace:
            while proc.poll() is None:
                elapsed=time.monotonic()-begin
                if elapsed>=args.seconds:break
                time.sleep(min(args.interval,args.seconds-elapsed))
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
                now=time.time_ns()//1_000_000
                heartbeat_age=now-pulse["utcMs"]
                if not -1000 <= heartbeat_age < 5000:
                    print(json.dumps(dict(elapsed_s=round(time.monotonic()-begin,1),
                                          heartbeat_age_ms=heartbeat_age, invalid_heartbeat=True)),flush=True)
                    raise RuntimeError("stale Editor heartbeat")
                latest=all_frames[-1][2] if all_frames else pre_paint
                memory=rss(proc.pid)
                peak=max(peak,memory)
                visibility={}
                if args.observer:
                    visibility=json.loads(subprocess.check_output([str(args.observer.resolve(strict=True)),
                                          str(proc.pid), str(ping['pid'])],timeout=5))
                print(json.dumps(dict(elapsed_s=round(time.monotonic()-begin,1),gpui_kib=memory,heartbeat_age_ms=heartbeat_age,
                                      unity_kib=rss(ping['pid']),ms_since_paint=now-latest,
                                      visibility=visibility,**stats(update))),flush=True)
                if memory > args.limit_mib*1024: raise RuntimeError("desktop exceeded diagnostic limit")
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)
    elapsed=time.monotonic()-begin
    end=time.time_ns()//1_000_000
    print(json.dumps(dict(total_s=round(elapsed,1),unique_fps=round(len(all_frames)/elapsed,2),
                          first_paint_ms=all_frames[0][2]-pre_paint if all_frames else None,
                          trailing_gap_ms=end-(all_frames[-1][2] if all_frames else pre_paint),
                          peak_desktop_kib=peak,**stats(all_frames))),flush=True)
    assert elapsed>=args.seconds and all_frames
    if args.tool:
        with path.open() as trace:
            assert any(line.startswith("MAGS_DOCK "+args.tool+" ") for line in trace), "requested tool never painted"
    assert call(lab,'ping',{})['epoch']==epoch
    after=call(lab,'editor_objects',dict(action='status',editorEpoch=epoch))
    assert all(after[k]==state[k] for k in ['playing','dirty','selection','activeScene'])
    print('Editor epoch, scene, selection, Play and dirty state preserved',flush=True)
