"""Private, offline-first workflow replays. No screen capture or input injection."""
from __future__ import annotations
from pathlib import Path
from functools import lru_cache
import array, base64, ctypes, hashlib, json, math, os, random, re, shutil
import sqlite3, ssl, subprocess, sys, tempfile, time, urllib.request, uuid, wave
from math import sin, cos, pi
from PIL import Image,ImageDraw,ImageFont,ImageOps,ImageFilter
import imageio_ffmpeg

FF=imageio_ffmpeg.get_ffmpeg_exe()
def sha(b): return hashlib.sha256(b).hexdigest()
def word(s): return re.fullmatch(r'[a-zA-Z0-9_-]{1,128}',s or '')
def plain(t,limit=72):
    if not isinstance(t,str) or re.search(r'(?i)https?:|[/\\@]|\b(secret|private|password|auth|key|token|credential|api|sk)[- _:=]|[A-Za-z0-9_-]{32,}',t):return ''
    clean=' '.join(re.sub(r"[^a-zA-Z0-9 ,.?()’'!–—-]",' ',t).split())
    return clean if len(clean)<=limit else clean[:limit-1].rsplit(' ',1)[0]+'…'
def story(work):
    # Plan from the selected task graph only. Never read terminal output or agent messages.
    name=plain(work['title'])
    tag=re.search(r'\b[A-Z]{2,8}-\d+\b',name)
    tag=tag[0] if tag else 'DEVLOG'
    tasks=work['tasks']
    finished=[t for t in tasks if t['status']=='done']
    count=len(finished)
    text=' '.join([name]+[plain(t['title']) for t in tasks]).lower()
    rescue='rescue' in text and ('coop' in text or 'co-op' in text or 'multiplayer' in text)
    topic=next((w for w in ('rescue','camera','movement','jump','inventory','menu','physics','audio','character','network','multiplayer','animation','lighting','input','level','save','dialogue','enemy','boss','terrain','map') if w in text),'gameplay')
    nouns={'camera':'camera angles','jump':'jump timing','inventory':'inventory slots','menu':'menu buttons','input':'button presses','save':'save files','network':'messages between players','multiplayer':'players on different computers','audio':'sound effects','physics':'things falling over','movement':'the way you move','gameplay':'the game rules','character':'the characters'}
    noun=nouns.get(topic,topic)
    active=sum(t['status']=='running' for t in tasks)
    waiting=sum(t['status'] in ['failed','blocked','interrupted','paused'] for t in tasks)
    progress=f'{count} of {len(tasks)} tasks are done. ' if len(tasks)!=1 else ('The task is done. ' if count else 'The task is still open. ')
    end=(progress+('Now we get to find out if both computers agree.' if rescue and active else 'We still have work to check.' if count<len(tasks) else 'That’s the task list. The final verdict belongs to the playtest.'))
    if waiting:end=progress+('One needs attention. ' if waiting==1 else f'{waiting} need attention. ')+'I’m leaving the blooper reel in.'
    if rescue:
        rows=[
            ('cold','Our teammate just fell over. Two people hit rescue. Who gets to help?','EVERYBODY?'),
            ('gag','Congratulations. We’ve invented a booking system for friendship.','TAKE A NUMBER'),
            ('code','First person there gets the spot. Everyone else, please form an orderly queue.','ONE AT A TIME'),
            ('unity','Drag this little guy out of reach, and the spot opens up again.','TOO FAR!'),
            ('code','But what if the rescue and the knockout happen at exactly the same time?','SAME FRAME'),
            ('gag','Imagine one screen says saved, and the other one says, what teammate?','AGREE. PLEASE.'),
            ('test','So the game checks the hit first, then decides if the rescue still counts.','CHECK THE RULES'),
            ('end',end,'STILL COOKING' if count<len(tasks) else 'TASKS COMPLETE')]
        lines=['if (spot.IsFree) Reserve();','if (hit) CheckHealth();']
        headline='RESCUE RULES'
    else:
        task=plain((finished or tasks)[-1]['title'],58) if tasks else ''
        subject=re.sub(r'^([A-Z]+-\d+\s*[—–-]?\s*)','',name).strip()[:50] or 'A new game feature'
        rows=[('cold',f'Today’s tiny little job? {subject}.','TINY LITTLE JOB'),
              ('gag',(f'Which became {len(tasks)} tasks. I should stop saying tiny.' if len(tasks)!=1 else 'Just one task. How much trouble could that possibly cause?'),'THE LIST GREW'),
              ('code',f'First, break down {noun} into things we can check one at a time.',noun.upper()[:21]),
              ('unity','Move one thing, then watch what changes. Yes, the little orange guy volunteered.','DRAG TO TEST'),
              ('code',('Here’s one item from the list. '+task+'.') if task else 'Now give each change its own check.','ONE SMALL STEP'),
              ('gag','I made a very expensive diagram. It has two boxes.','THE BUDGET'),
              ('test','A checkmark means a task finished. The game still has to survive a player.','TRY IT AGAIN'),
              ('end',end,'WORK IN PROGRESS' if count<len(tasks) else 'TASKS COMPLETE')]
        lines=[f'var {topic} = ReadInput();', 'if (changed) RunCheck();']
        headline=noun.upper()[:24]
    draft=work.get('draft')
    if isinstance(draft,dict):
        items=draft.get('beats'); sketches=draft.get('lines')
        if isinstance(items,list) and len(items)==7 and all(isinstance(x,dict) and 10<=len(plain(x.get('voice'),132))<=132 and plain(x.get('label'),22) for x in items):
            rows=[(rows[j][0],plain(x['voice'],132),plain(x['label'],22).upper()) for j,x in enumerate(items)]+[rows[-1]]
            if isinstance(sketches,list) and len(sketches)==2 and all(isinstance(v,str) and re.fullmatch(r'[a-zA-Z0-9_ ().!=+;<>&?-]{4,30}',v) and not re.search(r'(?i)password|secret|token|api.?key|[a-z0-9]{21}',v) for v in sketches):
                lines=sketches
    return dict(tag=tag,headline=headline,lines=lines,done=count,total=len(tasks),
                beats=[dict(kind=k,voice=v,label=l) for k,v,l in rows],
                checklist=[(plain(t['title'],41) or 'Workflow step',t['status']=='done') for t in (finished[-3:]+[t for t in tasks if t['status']!='done'][:2])])
def run(args,**kw):
    return subprocess.run(args,stderr=subprocess.PIPE,check=True,timeout=kw.pop('timeout',90),**kw)
def audio_pcm(path):
    return run([FF,'-v','error','-i',str(path),'-ac','1','-ar','24000','-f','s16le','-'],stdout=subprocess.PIPE).stdout
def eleven(plan,work,key,voice):
    if not key or not re.fullmatch('[a-zA-Z0-9]{10,64}',voice):raise ValueError('voice')
    texts=[b['voice'] for b in plan['beats']]
    script='\n\n'.join(texts)
    if len(script)>1600:raise ValueError('long script')
    req=urllib.request.Request('https://api.elevenlabs.io/v1/text-to-speech/'+voice+'/with-timestamps?output_format=mp3_44100_128',
        data=json.dumps({'text':script,'model_id':'eleven_multilingual_v2','voice_settings':{'stability':.37,'similarity_boost':.72,'style':.32,'speed':1.08}}).encode(),
        headers={'xi-api-key':key,'Content-Type':'application/json'})
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self,*a,**kw):return None
    ctx=ssl.create_default_context()
    if sys.platform=='darwin' and Path('/etc/ssl/cert.pem').is_file():ctx.load_verify_locations('/etc/ssl/cert.pem')
    op=urllib.request.build_opener(NoRedirect(),urllib.request.HTTPSHandler(context=ctx))
    response=work.parent/'voice-timing.json'
    if response.exists():
        data=json.loads(response.read_bytes())
    else:
        with op.open(req,timeout=65) as r:data=json.loads(r.read(10_000_000))
        save(response,json.dumps(data).encode())
    track=work/'voice.mp3'
    track.write_bytes(base64.b64decode(data['audio_base64'],validate=True))
    pcm=audio_pcm(track);align=data['alignment']
    chars=align['characters']
    if ''.join(chars)!=script:raise ValueError('alignment')
    i=0;starts=[0.]
    for v in texts[:-1]:
        i+=len(v)+2;starts.append(float(align['character_start_times_seconds'][i]))
    bounds=starts+[len(pcm)/48000.]
    if any(not (.35<b-a<24) for a,b in zip(bounds,bounds[1:])):raise ValueError('timing')
    at=0
    for j,txt in enumerate(texts):
        offsets=[m.start() for m in re.finditer(r'\S+',txt)][::5]
        plan['beats'][j]['wordGroups']=[max(0.,float(align['character_start_times_seconds'][at+n])-bounds[j]) for n in offsets]
        at+=len(txt)+2
    return pcm,bounds,'ElevenLabs'
def temp_audio(plan,work):
    pcm=bytearray();bounds=[0.];spoken=True
    for i,b in enumerate(plan['beats']):
        p=work/f'guide-{i}.aiff'
        try:
            if sys.platform!='darwin':raise ValueError()
            run(['/usr/bin/say','-v','Samantha','-r','194','-o',str(p),'--',b['voice']],timeout=15)
            voice=audio_pcm(p)
            if len(voice)<4000:raise ValueError()
        except Exception:
            voice=bytes(2*int(24000*max(2.1,len(b['voice'].split())/3.3)));spoken=False
        pcm+=voice+bytes(7200);bounds.append(len(pcm)/48000.)
    return pcm,bounds,'Guide voice' if spoken else 'Captions'
def mix(pcm,events,total,path):
    sr=24000; a=array.array('h',pcm)
    a.extend([0]*max(0,int(total*sr)-len(a)))
    rng=random.Random(43)
    # Short hand-built score, clicks, keyboard taps and slide whistles.
    for beat in range(int(total*4)):
        tm=beat*.25
        if beat%2==0:events.append((tm,'bass', [110,110,164.8,146.83,98,98,130.81,123.47][beat//2%8]))
        if beat%8 in (3,6):events.append((tm,'pluck', [659,493,587,440][beat//4%4]))
    for start,fx,hz in events:
        length,vol={'tap':(.042,1750),'snap':(.16,5400),'zip':(.22,2000),'bass':(.25,870),'pluck':(.13,700),'boing':(.38,3800)}[fx]
        at=int(start*sr)
        for j in range(min(int(sr*length),len(a)-at)):
            t=j/sr;u=t/length
            if fx=='tap':v=(rng.random()-.5)*1.3+sin(2*pi*hz*t)
            elif fx=='zip':v=(rng.random()-.5)*sin(pi*u)*2
            elif fx=='boing':v=sin(2*pi*(215*t+2.8*sin(39*t)))
            elif fx=='snap':v=sin(2*pi*(165*t-370*t*t))+.25*(rng.random()-.5)
            else:v=sin(2*pi*hz*t)+.28*sin(4*pi*hz*t)
            a[at+j]=max(-32000,min(32000,a[at+j]+int(vol*v*(1-u)**(1 if fx=='zip' else 3))))
    with wave.open(str(path),'wb') as w:
        w.setparams((1,2,sr,0,'NONE',''));w.writeframes(a.tobytes())
INK='#131622'; PAPER='#fffbee'; ACID='#dbff4d'; CORAL='#ff5940'; SKY='#73c7ff'; GRAY='#a1a8bf'
W,H=1280,720
@lru_cache(maxsize=192)
def font(size,style='heavy'):
    table={'heavy':('Avenir Next.ttc',8,'arialbd.ttf','DejaVuSans-Bold.ttf'),'normal':('Avenir Next.ttc',2,'arial.ttf','DejaVuSans.ttf'),'mono':('Menlo.ttc',1,'consolab.ttf','DejaVuSansMono-Bold.ttf'),'tall':('Avenir Next Condensed.ttc',8,'impact.ttf','DejaVuSans-Bold.ttf')}
    mac,i,win,lin=table[style]
    for p,j in [(Path('/System/Library/Fonts')/mac,i),(Path(os.environ.get('WINDIR','C:/Windows'))/'Fonts'/win,0),(Path('/usr/share/fonts/truetype/dejavu')/lin,0),(lin,0)]:
        try:return ImageFont.truetype(str(p),size,index=j)
        except OSError:pass
    return ImageFont.load_default(size)
def text(d,x,y,s,size=30,fill=PAPER,style='heavy',anchor='mm',stroke=0,limit=0):
    f=font(int(size),style)
    if limit and (length:=d.textlength(s,font=f))>limit:f=font(max(10,int(size*limit/length)),style)
    d.text((int(x),int(y)),s,font=f,fill=fill,anchor=anchor,stroke_width=stroke,stroke_fill=INK)
def clip(v):return max(0,min(1,v))
def smooth(v):
    a=clip(v);return a*a*(3-2*a)
def box(d,x,y,w,h,r,color,edge=None,n=1):d.rounded_rectangle((int(x),int(y),int(x+w),int(y+h)),r,fill=color,outline=edge,width=n)
def oval(d,x,y,w,h,c,edge=None,n=2):d.ellipse((x-w,y-h,x+w,y+h),fill=c,outline=edge,width=n)
def cursor(d,x,y,t,click):
    dent=1-.19*math.exp(-((t-click)/.054)**2)
    if 0<t-click<.22:
        z=(t-click)/.22;r=8+42*z;oval(d,x,y,r,r,None,ACID,max(1,round(5*(1-z))))
    pts=[(x+a*dent,y+b*dent) for a,b in [(0,0),(5,41),(14,31),(24,50),(33,46),(23,27),(38,25)]]
    d.polygon(pts,PAPER);d.line(pts+[pts[0]],INK,3,joint='curve')
def track(x,y,a,b,t):
    z=smooth(t);return x+(a-x)*z+sin(pi*z)*31,y+(b-y)*z-48*sin(pi*z)+sin(z*5*pi)*1.6
# Camera-space box mesh with articulated feet, arms, visor and antenna.
def cuboid(draw,center,dims,ang,base,scale,pitch=.39):
    x,y,z=center;w,h,l=dims;pts=[]
    for i in range(8):
        a=x+(1 if i&1 else -1)*w/2;b=y+(1 if i&2 else -1)*h/2;c=z+(1 if i&4 else -1)*l/2
        px=a*cos(ang)+c*sin(ang);pz=c*cos(ang)-a*sin(ang)
        pts.append((base[0]+px*scale,base[1]-(b*cos(pitch)-pz*sin(pitch))*scale,pz*cos(pitch)+b*sin(pitch)))
    faces=[(0,1,3,2),(4,6,7,5),(0,2,6,4),(1,5,7,3),(2,3,7,6),(0,4,5,1)]
    for j in sorted(range(6),key=lambda i:sum(pts[k][2] for k in faces[i])):
        yield j,[(int(pts[k][0]),int(pts[k][1])) for k in faces[j]]
def bot(d,x,y,s,t,ang=.34,c=CORAL,jump=0):
    base=(x,y-jump)
    oval(d,x,y+7,s*.92,s*.19,'#202633')
    def block(px,py,pz,w,h,l,col):
        rgb=tuple(bytes.fromhex(col[1:]))
        for j,pts in cuboid(d,(px,py,pz),(w,h,l),ang,base,s):
            col2=tuple(min(255,int(a*[.79,1,.59,.76,1.21,.5][j])) for a in rgb)
            d.polygon(pts,col2)
    for side in [-1,1]:
        step=sin(t*10)*side
        block(side*.37,.27+.1*max(0,step),.09+step*.15,.49,.37,.69,'#393454')
    bob=math.sin(9*t)*.045
    for side in [-1,1]:block(side*.83,1.04+bob+.22*sin(t*7+side),.08,.29,.52,.42,'#ffb633')
    block(0,1.14+bob,0,1.4,1.29,1.06,c)
    block(0,1.19+bob,.54,1.12,.65,.1,'#172038')
    for side in [-1,1]:block(side*.24,1.2+bob,.61,.14,.042 if t%3.2<.1 else .27,.08,'#e2ff94')
    block(0,1.97+bob,0,.075,.38,.075,INK);block(0,2.21+bob,0,.22,.2,.22,ACID)
def reveal(line,span,seed):
    rng=random.Random(seed);times=[];t=.24
    for c in line:
        t+=rng.uniform(.057,.15)+(.14 if c in ' (.' else 0);times.append(t)
    k=min(1,span*.89/t);return [x*k for x in times]
def stage(d,t,base):
    d.rectangle((0,0,W,H),base)
    for i in range(-8,10):
        d.line((640+i*65,235,640+i*210,750),fill='#384059',width=2)
    for i in range(11):
        y=235+4.3*i*i;d.line((0,y,1280,y),fill='#384059',width=2)
def ui(d,x,y,w,h):
    box(d,x,y,w,h,19,'#171b2a','#58617a',3)
    for i,c in enumerate([CORAL,'#ffba34',ACID]):oval(d,x+28+i*24,y+24,6,6,c)
def frame(plan,i,t,span,keys):
    b=plan['beats'][i];kind=b['kind'];u=t/span
    img=Image.new('RGB',(W,H),INK);d=ImageDraw.Draw(img)
    if kind in ('cold','gag','end'):
        stage(d,t,'#282d46')
        jump=130*max(0,1-(t*2.7-1.1)**2)+27*abs(sin(t*3.5))
        if kind=='gag':
            for n in range(14):
                a=2*pi*n/14+.13*t;v=a+.17
                d.polygon([(645,339),(645+1010*cos(a),339+1010*sin(a)),(645+1010*cos(v),339+1010*sin(v))],'#343b58')
            for j in (range(7) if i==1 else []):
                z=clip((t-.09*j)/.62);height=410*(1-z)**2
                bot(d,156+j*154,488+19*sin(j)-height,61,t+j,.28*sin(t*2+j),CORAL if j%2 else SKY)
                text(d,156+j*154,303-height,'0'+str(j+1),27,ACID,'mono')
            if i==1:
                box(d,472,485,345,56,8,CORAL,INK,4);text(d,645,512,'NEXT  /  01',34)
            else:
                for j,col in enumerate([SKY,CORAL]):
                    x=358+j*565;shake=7*sin(42*t) if 0.36<u<.63 else 0
                    box(d,x-215+shake,229,430,270,28,INK,'#909bbb',6)
                    bot(d,x+shake,437,84,t+j,.35*(-1 if j else 1),col,12*abs(sin(4*t)))
                    text(d,x,532,'MACHINE 0'+str(j+1),25,GRAY,'mono')
                text(d,641,365,'=' if u>.63 else '?',119,ACID,stroke=5)

        elif kind=='cold':
            bot(d,615,531,125,t,.45*sin(t*3),CORAL,jump)
            for j in (-1,1):
                x=640+j*(376+430*(1-smooth(t/.7)))
                bot(d,x,492,88,t+.4, -j*.46,SKY if j<0 else '#be7aff',jump*.42)
                text(d,x,230+13*sin(t*6),'?',104,ACID,stroke=6)
        else:
            bot(d,301,518,130,t,.38*sin(t*3),CORAL,jump*.32)
            text(d,825,352,f"{plan['done']} / {plan['total']}",137,ACID,'heavy',stroke=5,limit=605)
            text(d,825,450,'TASKS FINISHED',32,PAPER,'mono')
        text(d,640,134,b['label'],int(88+11*math.exp(-t*5)*sin(t*21)),ACID if kind=='gag' else PAPER,'tall',stroke=5,limit=1100)
    if kind=='code':
        stage(d,t,'#272d45');ui(d,96,94,1088,460)
        text(d,640,120,plan['headline']+'    /    LOGIC SKETCH',21,GRAY,'mono')
        text(d,151,200,'01     void UpdateRules() {',38,SKY,'mono','lm')
        line=plan['lines'][0 if i==2 else 1];n=sum(a<t for a in keys);prefix=line[:n]
        text(d,151,279,'02',36,GRAY,'mono','lm');text(d,282,279,prefix,39,ACID,'mono','lm')
        if int(t*3)%2==0 or n<len(keys):
            k=286+d.textlength(prefix,font=font(39,'mono'));d.rectangle((k,256,k+3,300),PAPER)
        text(d,151,359,'03     }',38,SKY,'mono','lm')
        box(d,145,424,975,84,12,'#2c3449')
        text(d,176,465,'RUN    /    '+b['label'],34,PAPER,'heavy','lm')
        cursor(d,*track(955,475,283,276,t/.31),t,.31) if t<.67 else None
    if kind=='unity':
        ui(d,53,84,1174,472);box(d,250,136,722,394,5,'#546689')
        text(d,641,109,'UNITY    /    SCENE RECONSTRUCTION',18,GRAY,'mono')
        text(d,77,164,'Hierarchy',20,PAPER,'normal','lm')
        for j,v in enumerate(['Scene','Camera','Player','Trigger']):
            if j==2:box(d,64,275,176,37,6,'#316fc1')
            text(d,80,201+j*46,'› '+v,21,PAPER,'normal','lm')
        text(d,999,168,'Inspector',23,PAPER,'heavy','lm')
        text(d,999,215,'Transform',19,GRAY,'normal','lm')
        v=smooth((u-.25)/.49);px=470+310*v;py=430-47*sin(pi*v)
        text(d,999,260,'X   '+format(1+v*6,'.2f'),21,ACID,'mono','lm')
        for q in range(11):
            d.line((254,245+q*26,969,245+q*26),'#7486a4');d.line((260+q*70,243,260+q*70,508),'#7486a4')
        oval(d,465,434,135,59,None,ACID if v<.45 else CORAL,5)
        bot(d,px,py,78,t, .3-.62*v)
        d.line((px,py-50,px+85,py-50),CORAL,6);d.polygon([(px+82,py-62),(px+102,py-50),(px+82,py-38)],CORAL)
        if u>.67:text(d,632,190,b['label'],47,ACID,stroke=4)
        cursor(d,*(track(149,292,535,380,u/.25) if u<.25 else (px+65,py-50)),t,span*.25)
    if kind=='test':
        ui(d,126,85,1028,463);text(d,640,121,'WORKFLOW   /   '+plan['tag'],22,GRAY,'mono')
        for j,(s,ok) in enumerate(plan['checklist']):
            y=189+j*69;z=smooth((t-.21*j)/.22)
            box(d,173,y-26,922,56,7,'#293046')
            text(d,197,y,('DONE' if ok else 'OPEN') if z>.5 else '···',20,ACID if ok else '#ffbc69','mono','lm')
            text(d,317+35*(1-z),y,s,28,PAPER,'normal','lm',limit=745)
        cursor(d,*track(884,154,296,360,u*1.6),t,span*.59)
    # Cut on action, with quick digital push-ins, elastic holds and a wipe.
    zoom=1+.035*u+(.13*smooth((u-.66)/.1) if kind in ('code','gag') else 0)
    if zoom>1.001:
        w,h=int(W/zoom),int(H/zoom)
        img=img.crop(((W-w)//2,(H-h)//2,(W+w)//2,(H+h)//2)).resize((W,H),Image.Resampling.BILINEAR)
        d=ImageDraw.Draw(img)
    box(d,37,27,226,37,7,INK);text(d,150,46,'MAGS  /  REPLAY',18,ACID,'mono')
    text(d,1236,46,plan['tag']+'   '+str(i+1).zfill(2),20,PAPER,'mono','rm',stroke=1)
    words=b['voice'].split();parts=[words[n:n+5] for n in range(0,len(words),5)]
    q=max(0,sum(mark<=t for mark in b['wordGroups'])-1) if 'wordGroups' in b else min(len(parts)-1,int(u*len(parts)))
    s=' '.join(parts[q])
    width=min(1170,int(d.textlength(s,font=font(46)))+63)
    box(d,640-width/2,585,width,80,14,INK)
    text(d,640,624,s,46,ACID if q==len(parts)-1 else PAPER,limit=width-35)
    d.rectangle((0,H-7,W*(i+u)/8,H),ACID)
    if i>0 and t<.17:
        x=round(W*(1-smooth(t/.17)));d.polygon([(0,0),(x,0),(x-155,H),(0,H)],CORAL if i%2 else ACID)
    return img
def stamp(t):
    ms=round(t*1000);return f'{ms//3600000:02}:{ms//60000%60:02}:{ms//1000%60:02},{ms%1000:03}'
def save(path,data):
    tmp=path.with_name('.new-'+uuid.uuid4().hex)
    with tmp.open('xb') as f:f.write(data)
    tmp.replace(path)
def render(plan,out,mode,key=None,voice='TX3LPaxmHKxFdv7VOQHJ',progress=lambda n:None):
    if mode not in ('preview','narrate'):raise ValueError('mode')
    out.mkdir(parents=True,exist_ok=True)
    if shutil.disk_usage(out).free < 200*2**20:raise OSError('storage')
    shape=json.dumps(plan,ensure_ascii=False,indent=2).encode()
    save(out/'storyboard.json',shape)
    save(out/'script.txt',('\n\n'.join(b['voice'] for b in plan['beats'])+'\n').encode())
    with tempfile.TemporaryDirectory(dir=out) as td:
        work=Path(td)
        if mode=='narrate':
            data,times,source=eleven(plan,work,key,voice)
            save(out/'narration.mp3',(work/'voice.mp3').read_bytes())
        else:data,times,source=temp_audio(plan,work)
        if times[-1]>120:raise ValueError('duration')
        fps=30; events=[];captions=[];edits=[]
        for i,b in enumerate(plan['beats']):
            a,z=times[i:i+2];span=z-a
            events.extend([(a,'snap',0),(a+.01,'zip',0)])
            if b['kind']=='gag':events.append((a+.32,'boing',0))
            if b['kind']=='unity':events.extend([(a+span*.25,'tap',980),(a+span*.75,'tap',690)])
            keys=reveal(plan['lines'][0 if i==2 else 1],span,27+i) if b['kind']=='code' else []
            events+= [(a+x,'tap',880+(n*117)%430) for n,x in enumerate(keys)]
            words=b['voice'].split();parts=[' '.join(words[n:n+5]) for n in range(0,len(words),5)]
            marks=[a+x for x in b.get('wordGroups',[span*q/len(parts) for q in range(len(parts))])]+[z]
            for q,part in enumerate(parts):
                captions.append(f'{len(captions)+1}\n{stamp(marks[q])} --> {stamp(marks[q+1])}\n{part}\n')
            edits.append(dict(shot=i+1,kind=b['kind'],start=a,end=z,keystrokes=keys))
        save(out/'captions.srt','\n'.join(captions).encode())
        save(out/'timeline.json',json.dumps(dict(fps=fps,audio=source,clips=edits),indent=2).encode())
        mix(data,events,times[-1],work/'mix.wav')
        # Keep the timeline as independently editable ranges in a single, fast-start H.264 master.
        cmd=[FF,'-v','error','-f','rawvideo','-vcodec','rawvideo','-pix_fmt','rgb24','-s','1280x720','-r',str(fps),'-i','pipe:0',
             '-i',str(work/'mix.wav'),'-c:v','libx264','-preset','veryfast','-threads','3','-crf','20','-pix_fmt','yuv420p',
             '-g','60','-force_key_frames',','.join(str(t) for t in times[:-1]),'-c:a','aac','-b:a','160k','-movflags','+faststart','-shortest',str(work/'cut.mp4')]
        child=subprocess.Popen(cmd,stdin=subprocess.PIPE,stderr=subprocess.DEVNULL)
        try:
            for i,edit in enumerate(edits):
                a,z=edit['start'],edit['end']
                progress(i+1)
                for n in range(math.ceil(a*fps),math.ceil(z*fps)):
                    im=frame(plan,i,n/fps-a,z-a,edit['keystrokes'])
                    child.stdin.write(im.tobytes())
            child.stdin.close()
            if child.wait(timeout=45)!=0:raise OSError('encode')
        finally:
            if child.poll() is None:child.kill();child.wait()
        film=work/'cut.mp4'
        if film.stat().st_size>64*1024*1024:raise ValueError('movie too large')
        run([FF,'-v','error','-xerror','-i',str(film),'-map','0:v','-map','0:a','-f','null','-'])
        # Split at the actual forced key frames without transcoding or wasting generation credits.
        shots=out/'shots';shots.mkdir(exist_ok=True)
        run([FF,'-v','error','-y','-i',str(film),'-c','copy','-f','segment','-segment_times',','.join(str(x) for x in times[1:-1]),'-segment_time_delta','0.018','-reset_timestamps','1',str(shots/'take-%02d.mp4')])
        movie=film.read_bytes();film.replace(out/'cut.mp4')
        return dict(bytes=len(movie),hash=sha(movie),duration=round(times[-1],2),voice=source)

def main():
    os.umask(0o077)
    req=json.loads(sys.stdin.buffer.read(1_048_577))
    if not re.fullmatch('[a-f0-9]{64}',req['id']) or not word(req['idea']):raise ValueError('job')
    out=Path.home()/'.mags-private'/'devlogs'/req['id']
    if out.resolve()!=out or not out.is_dir():raise ValueError('directory')
    plan=story(req)
    result=render(plan,out,req['mode'],req.get('apiKey'),req.get('voice','TX3LPaxmHKxFdv7VOQHJ'))
    print(json.dumps(result),flush=True)
if __name__=='__main__':main()
