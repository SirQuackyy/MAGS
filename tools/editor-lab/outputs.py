"""Make a local turntable and audio fixture in an empty marked output lab."""
import argparse, json, math, pathlib, shutil, struct, wave
from math import sin,cos,pi
parser=argparse.ArgumentParser()
parser.add_argument("lab", type=pathlib.Path)
parser.add_argument("before",type=pathlib.Path)
parser.add_argument("after",type=pathlib.Path)
parser.add_argument("--movie",type=pathlib.Path)
parser.add_argument("--review-set",action="store_true")
args=parser.parse_args()
lab=args.lab.resolve(strict=True)
assert (lab/'.mags-disposable').is_file() and not (lab/'ProjectSettings').exists()
assets=lab/'Assets'
assets.mkdir(exist_ok=True)
assert not any(assets.iterdir())
shutil.copyfile(args.before,assets/'01  Pier before.png')
shutil.copyfile(args.after,assets/'02  Beacon lit.png')
points=[]
colors=[]
def ring(y0,y1,r0,r1,color,count=8):
    def pos(i,y,r):return [cos(2*pi*i/count)*r,y,sin(2*pi*i/count)*r]
    for i in range(count):
        a,b,c,d=pos(i,y0,r0),pos(i+1,y0,r0),pos(i+1,y1,r1),pos(i,y1,r1)
        points.extend([list(pt) for pt in [a,d,c,a,c,b]])
        colors.extend([color]*6)
copper=[0.63,0.32,0.09]
iron=[0.125,0.19,0.25]
for y,z,r,s,c in [(-.9,-.8,.54,.54,iron),(-.8,-.72,.54,.43,copper),(-.72,-.57,.43,.37,iron),
                   (-.57,-.51,.43,.43,copper),(-.51,.46,.36,.39,[1.,.65,.11]),(.46,.55,.52,.52,copper),
                   (.55,.79,.52,.19,iron),(.79,.85,.19,.19,copper),(.85,.96,.19,0.,iron)]:
    ring(y,z,r,s,c)
for i in range(8):
    start=len(points)
    ring(-.56,.49,.029,.029,iron,5)
    for pt in points[start:]:
        pt[0]+=.405*cos(i*pi/4)
        pt[2]+=.405*sin(i*pi/4)
def v3(values):return b''.join(struct.pack('<fff',*v) for v in values)
p=v3(points)
data=p+v3(colors)
doc={'asset':{'version':'2.0'},'scene':0,'scenes':[{'nodes':[0]}],'nodes':[{'name':'Pier Lantern','mesh':0}],
     'meshes':[{'primitives':[{'attributes':{'POSITION':0,'COLOR_0':1}}]}],
     'buffers':[{'byteLength':len(data)}],'bufferViews':[{'buffer':0,'byteOffset':k,'byteLength':len(p)} for k in [0,len(p)]],
     'accessors':[{'bufferView':i,'componentType':5126,'count':len(points),'type':'VEC3','min':list(map(min,zip(*a))),'max':list(map(max,zip(*a)))} for i,a in enumerate([points,colors])]}
header=json.dumps(doc,separators=(',',':')).encode()
header+=b' '*(-len(header)%4)
(assets/'03  Lantern.glb').write_bytes(struct.pack('<4sIIII',b'glTF',2,len(header)+len(data)+28,len(header),0x4E4F534A)+header+struct.pack('<II',len(data),0x004E4942)+data)
with wave.open(str(assets/'04  Pier chime.wav'),'wb') as out:
    out.setparams((1,2,44100,0,'NONE','not compressed'))
    def sample(t):
        return 5500*min(1,t*200)*math.exp(-2*t)*(sin(2*pi*523.25*t)+.44*sin(2*pi*789*t)+.2*sin(2*pi*1120*t))
    out.writeframes(b''.join(struct.pack('<h',int(sample(i/44100))) for i in range(44100*3)))
(assets/'05  Lantern notes.md').write_text('Pier lighting study\n\nCompare the unlit and triggered HUD captures.\nCheck the lantern silhouette at three-quarter view.\nListen for a clean chime tail.\n\nLocal review fixtures only.\n')

if args.movie:
    if args.movie.suffix.lower() != ".mp4":
        parser.error("Use a local MP4 recording")
    shutil.copyfile(args.movie,assets/'06  Pier playtest.mp4')
if args.review_set:
    folder=lab/'_Staging/pier/models'
    folder.mkdir(parents=True,exist_ok=False)
    shutil.copyfile(assets/'03  Lantern.glb',folder/'Lantern.glb')
    shutil.copyfile(args.after,folder/'Lantern_reference.png')
    shutil.copyfile(assets/'04  Pier chime.wav',folder/'Lantern_sound.wav')
