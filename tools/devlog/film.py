"""Private, offline-first workflow replays. No screen capture or input injection."""
from __future__ import annotations
from pathlib import Path
from functools import lru_cache
import array, base64, hashlib, json, math, os, random, re, shutil
import ssl, subprocess, sys, tempfile, urllib.request, uuid, wave
from math import sin, cos, pi
from PIL import Image,ImageDraw,ImageFont
import imageio_ffmpeg

FF=imageio_ffmpeg.get_ffmpeg_exe()
def sha(b): return hashlib.sha256(b).hexdigest()
def word(s): return re.fullmatch(r'[a-zA-Z0-9_-]{1,128}',s or '')
def plain(t,limit=72):
    if not isinstance(t,str) or re.search(r'(?i)https?:|\bbearer\s+|\b(?:ghp_|gho_|AKIA|ASIA)[a-z0-9_-]{10,}|[/\\@]|\b(secret|private|password|auth|key|token|credential|api|sk)[- _:=]|[A-Za-z0-9_-]{32,}',t):return ''
    t=re.sub(r'\[[^\[\]]{1,100}\]',' ',t)
    clean=' '.join(re.sub(r"[^a-zA-Z0-9 ,.?()’'!–—-]",' ',t).split())
    return clean if len(clean)<=limit else clean[:limit-1].rsplit(' ',1)[0]+'…'
def story(work):
    # Plan from the selected task graph only. Never read terminal output or agent messages.
    name=plain(work['title'])
    tag=re.search(r'\b[A-Z]{2,8}-\d+\b',name)
    tag=tag[0] if tag else 'DEVLOG'
    tasks=work['tasks']
    done_states={'done','completed','succeeded','complete','applied'}
    finished=[t for t in tasks if t['status'] in done_states]
    count=len(finished)
    text=' '.join([name]+[plain(t['title']) for t in tasks]).lower()
    # Match a demonstrated mechanic using the task descriptions, never a project ID.
    rescue=all(w in text for w in ('rescue','damage','reserv')) and any(w in text for w in ('co-op','multiplayer','coop'))
    seed=int(sha((name+'|'+str(len(finished))).encode())[:7],16)
    prop=['tower','button','queue'][seed%3]
    gate=plain(work.get('gate'),30).lower()
    goal=plain(work.get('goal'),92)
    blocked=[t for t in tasks if t['status'] in ('failed','blocked','interrupted','paused','cancelled','rejected')]
    unfinished=[t for t in tasks if t not in finished]
    important=(blocked or unfinished or finished[-1:] or [{}])[0]
    title=plain(important.get('title'),54)
    result=next((plain(t.get('summary'),78) for t in reversed(finished) if plain(t.get('summary'),78)),'')
    idea=re.sub(r'^([A-Z]+-\d+\s*[—–-]?\s*)','',name).strip() or goal or 'a new idea'
    subject=plain(idea,60).rstrip('.')
    noncode=any(k in text for k in ('soundtrack','music','illustrat','concept art','sprite','character design','marketing','logo','dialogue','storyboard','localiz','documentation','writing','research','pitch','narrative','voiceover','sound design'))
    unity=any(k in text for k in ('unity','physics','collis','gameplay','movement','scene','jump','player','camera','terrain','platform','rescue','rigging','prefab'))
    if any(k in text for k in ('inventory','stack','save file','layers')):prop='tower'
    if any(k in text for k in ('click','menu','input','button','switch')):prop='button'
    topic=next((w for w in ('rescue','camera','movement','jump','inventory','menu','physics','audio','character','network','multiplayer','animation','lighting','input','level','save','dialogue','enemy','boss','terrain','map') if w in text),'gameplay')
    nouns={'camera':'camera angles','jump':'jump timing','inventory':'inventory slots','menu':'menu buttons','input':'button presses','save':'save files','network':'messages between players','multiplayer':'players on different computers','audio':'sound effects','physics':'things falling over','movement':'the way you move','gameplay':'the game rules','character':'the characters'}
    noun=nouns.get(topic,topic)
    active=sum(t['status']=='running' for t in tasks)
    waiting=len(blocked)
    progress=f'{count} of {len(tasks)} tasks are done. ' if len(tasks)!=1 else ('The task is done. ' if count else 'The task is still open. ')
    end=(progress+('Now we get to find out if both computers agree.' if rescue and active else 'We still have work to check.' if count<len(tasks) else 'That’s the task list. The final verdict belongs to the playtest.'))
    if waiting:end=progress+('One needs attention. ' if waiting==1 else f'{waiting} need attention. ')+'I’m leaving the blooper reel in.'
    if not tasks:end='There’s no task list yet. This is the idea on paper.'
    if not tasks or waiting or count==0:rescue=False
    if rescue:
        prop='queue'
        rows=[
            ('cold','Steve’s down. I’ll just hold the button and pick him up.','STEVE'),
            ('gag','Oh. You pressed it too. Great. We’ve invented a waiting room.','NOW SERVING'),
            ('code','So I gave Steve one parking spot. For a person.','ONE AT A TIME'),
            ('unity','If I drag Blue out of reach… yoink. Now Purple gets a turn.','YOUR TURN'),
            ('code','But what if Steve gets hit the exact same instant I save him?','SAME FRAME'),
            ('gag','On my screen, Steve’s fine. On yours… lovely service.','STEVE'),
            ('test','So the game checks the hit first. If he’s still hanging on, we can pick him up.','HIT FIRST'),
            ('end','Steve? Buddy. Why are you back in line?' if not waiting else end,'NOW SERVING')]
        lines=['if (free) Claim();','Hit(); Help();']
        headline='RESCUE RULES'
    else:
        metaphor={
            'queue':('Here’s my to-do list. Apparently it needs a ticket machine.','TAKE A NUMBER','Hang on. Who gave the to-do list a ticket?'),
            'tower':('I put all the pieces in one place. Gravity had feedback.','VERY STABLE','Okay. Who put that one on top?'),
            'button':('It sounded like one button. So I made the button a sensible size.','TINY BUTTON','I might make that button a bit smaller.')}[prop]
        process='notes' if noncode or not tasks else 'code'
        middle='unity' if unity and tasks else 'notes'
        status='Still on the list' if unfinished else 'Last change'
        detail=plain(important.get('summary'),75) if blocked else result
        point=(detail or title or goal or subject).rstrip('.')
        hook=['Here’s what I wanted to try. ','I thought this would be quick. ','I keep coming back to one problem. '][seed%3]
        change=('Here’s what actually changed. '+result.rstrip('.')+'.') if result else ('The first thing on my list? '+(plain(tasks[0]['title'],67) if tasks else subject)+'.')
        next_line=('Then I got stuck here. '+point+'.') if blocked else ('This part still needs a check. '+title+'.') if unfinished and title else ('The next thing I want to try is breaking it.' if tasks else 'I haven’t built it yet, so this is a sketch.')
        rows=[('cold',hook+subject+'.',subject[:22]),
              ('gag',metaphor[0],metaphor[1]),
              (process,change,noun.upper()[:21]),
              (middle,'If I move Blue over here, does it still work?' if middle=='unity' else 'I wrote this part down before I could talk myself out of it.',status.upper()),
              ('code' if process=='code' and unity else 'notes',next_line,'EDGE CASE' if not blocked else 'STUCK HERE'),
              ('compare','My plan on the left. Reality, as usual, on the right.','PLAN VS REALITY'),
              ('test',end if active or waiting or not tasks else progress+'I still want to see someone try it.', 'SAVED PROGRESS'),
              ('end',metaphor[2] if tasks else end,'ONE MORE THING')]
        lines=[f'var {topic} = ReadInput();','if (changed) RunCheck();']
        headline=noun.upper()[:24]
    # Each request uses its own newly written script when one is available.
    # Never depend on a particular project, game, workflow ID or task count.
    draft=work.get('draft')
    if isinstance(draft,dict):
        items=draft.get('beats'); sketches=draft.get('lines')
        if isinstance(items,list) and len(items) in (7,8) and all(isinstance(x,dict) and len(plain(x.get('voice'),124))>=3 and plain(x.get('label'),22) for x in items):
            rescue=False
            prop=draft.get('prop') if draft.get('prop') in ('tower','queue','button') else prop
            variants={'code','gag','test','unity','notes','compare'}
            shots=[x.get('shot') if x.get('shot') in variants else rows[j][0] for j,x in enumerate(items)]
            shots[0]='cold'
            if len(items)==8:
                shots[-1]='end'
                if not set(shots[1:7])&{'notes','code','unity'}:shots[2]='notes'
                if 'test' not in shots:shots[6]='test'
            rows=[(shots[j],plain(x['voice'],124),plain(x['label'],22).upper()) for j,x in enumerate(items)]+([('end',end,'SAVED PROGRESS')] if len(items)==7 else [])
            if isinstance(sketches,list) and len(sketches)==2 and all(isinstance(v,str) and re.fullmatch(r'[a-zA-Z0-9_ ().!=+;<>&?-]{4,30}',v) and not re.search(r'(?i)password|secret|token|api.?key|[a-z0-9]{21}',v) for v in sketches):
                lines=sketches
    beats=[];line_no=0
    for kind,voice,label in rows:
        item=dict(kind=kind,voice=voice,label=label)
        if kind=='code':
            item['line']=line_no%2
            line_no+=1
        beats.append(item)
    visible=(finished[-3:]+unfinished[:2]) if tasks else []
    snapshot=[dict(title=plain(t.get('title'),46) or 'Workflow step',status=plain(t['status'],20).upper(),
                   result=plain(t.get('summary'),76),attempts=t.get('attempts',0),
                   stages=[plain(x,52) for x in t.get('stages',[])[:3] if plain(x,52)]) for t in visible]
    return dict(tag=tag,headline=headline,lines=lines,done=count,total=len(tasks),prop=prop,
                rescue=rescue,seed=seed,subject=subject,goal=goal,gate=gate,history=snapshot,beats=beats,
                checklist=[(plain(t['title'],41) or 'Workflow step',t['status'] in done_states) for t in visible])
# The same director runs in the embedded desktop renderer and the isolated cloud job.
# A selection contains only the chosen tasks. No local project file is opened here.
PRESETS={'short':(45,1600),'medium':(180,4000),'long':(480,9500),'deep':(900,18000)}
STYLES=('mixed','technical','playful','studio')
# An analogy, a mechanism, and a proposed check. Never imply these tests were run.
LESSONS=[
 ('network|sync|multiplayer|co-op|host|replica|peer','Two clocks','Messages can arrive in a different order than they left.','I would label each update with its turn, like a number on a bakery ticket.','What if yesterday’s message is the last one to arrive?','packets','if (tick < last) return;'),
 ('rescue|reserve|claim|ownership','One seat','Two people can both see the same empty seat.','A reservation ties that spot to one person until they finish or let go.','What if they walk away in the middle?','queue','if (slot.Free) TryClaim();'),
 ('collision|physics|movement|jump|gravity','Between frames','A fast object can cross a thin floor between two pictures.','Checking the path between those pictures can catch a crossing.','I’d compare the same jump at two different frame rates.','motion','Sweep(start, end);'),
 ('input|click|controls|button|keyboard','The held button','One long press can cover a surprising number of frames.','An edge detects the instant a button changes from up to down.','If I hold it for a second, how many actions should happen?','wave','if (pressedNow) Act();'),
 ('sound|music|audio|voice|mix|record','Room to breathe','Two sounds playing together can hide each other.','Ducking briefly lowers one track so the important sound has room.','I’d listen once on headphones and once through a tiny speaker.','wave','Mix(music, voice);'),
 ('sprite|art|colour|color|logo|light|shader|texture|illustrat','The silhouette','Details vanish when the picture gets small.','Value is how light or dark a color looks. Separation makes the outline easier to read.','Can I still spot the subject if I squint?','palette','PreviewAtSmallSize();'),
 ('camera|animat|rig|pose|cutscene','The in-between','Two nice poses can still look strange when they move.','Spacing changes how fast the eye reads a movement between poses.','I’d freeze it halfway through and check the silhouette.','motion','SamplePose(time);'),
 ('save|load|restore|cache|checkpoint|persist','Time travel','An older save can be missing a field that just got added.','A version number gives the loader a chance to translate the old format.','Can I quit halfway through writing and still open the last good copy?','stack','ReadVersion(data);'),
 ('pool|performance|memory|allocat|budget','Borrow and return','Creating a fresh object every frame can leave piles of cleanup work.','A pool lends out old objects. Each one needs a reset before it comes back.','I’d borrow the same object twice and look for leftovers.','stack','ResetBeforeReuse();'),
 ('dialogue|dialog|story|writing|text|localiz|menu|interface|layout','One more word','A sentence that fits in one language can overflow in another.','Wrapping trades width for height. That moves everything underneath.','What happens if the longest line gets twice as long?','layout','MeasureBeforeLayout();'),
 ('damage|combat|health|boss|hurt|score','Same instant','Two events in the same frame still need an order.','A tie breaker makes the outcome repeatable when both events share a timestamp.','I’d swap their arrival order and compare the outcome.','packets','SortByTickThenOrder();'),
 ('test|qa |verify|check|validation|replay|audit','The control','If I change two things at once, which one fixed the problem?','A repeatable test keeps the starting conditions and changes one input.','I’d deliberately break the rule once to see if the check notices.','scope','Compare(actual, expected);'),
 ('build|compile|package|install|deploy|release','Fresh start','A local build can depend on something left over from yesterday.','A clean build starts with declared inputs and leaves old outputs behind.','Would someone starting from an empty folder get the same result?','stack','Build(cleanInputs);'),
 ('data|contract|schema|protocol|service|message|event','The handoff','One side writes a message. The other side has to know what every field means.','A contract gives those fields names, types and rules about missing values.','I’d try leaving out one required value.','graph','Validate(fields);'),
 ('plan|design|research|proposal|review','First draft','A promising idea can hide a surprisingly risky assumption.','A small prototype isolates one question before the rest of the work depends on it.','Which result would make me change my mind?','layout','CheckAssumption();'),
 ('','The smallest example','Every change has a starting point and an outcome we care about.','A useful comparison keeps the starting point fixed and changes one thing.','What is the smallest example where I could see the difference?','graph','Compare(before, after);')]
LENSES=[
 ('Before','What does someone see just before this matters?','I’d save that moment so there’s a fair comparison afterwards.'),
 ('First try','Imagine coming in cold with no instructions.','Where would you look first, and is that where the change shows up?'),
 ('One variable','I want to isolate the part that changed.','Everything else gets to sit quietly in the corner for this one.'),
 ('Second try','Now I’d do the same thing twice.','An extra copy or an extra step would be a pretty big clue.'),
 ('Boundary','Where exactly does the rule stop applying?','I want one example just inside that line and another just outside.'),
 ('Nothing there','Take away the first thing this depends on.','Would I get a useful explanation, a blank screen, or an extremely awkward silence?'),
 ('Interruption','Pause right in the middle, then come back.','What should survive the break, and what should start fresh?'),
 ('Scale','The tiny version is easy to follow. Now imagine a hundred of them.','Which detail would become impossible to keep track of first?'),
 ('Handoff','Imagine handing this to someone who missed the entire conversation.','Could they tell what changed from the result alone?'),
 ('Backwards','I’d also try the old example again.','Usually that’s where I find out what I accidentally traded away.'),
 ('Visibility','How could I make the invisible part obvious for one frame?','A temporary label can answer a question that takes ages to explain out loud.'),
 ('Slow motion','I’d stretch the interesting moment out, one step at a time.','The first point where the two versions disagree is the one I want.'),
 ('Undo','Now suppose I decide the previous version was better.','Which part would I need to put back, and what else depends on it?'),
 ('Out of order','Try the last step first. Yes, on purpose.','A hidden assumption about order is much easier to see backwards.'),
 ('Evidence','What would actually convince me the change worked?','I want something I can point at, reproduce, and compare against the earlier version.'),
 ('Next person','What would I leave in the notes for the next person?','A tiny example beats a page of me insisting that everything makes perfect sense.')]
def director(doc):
    preset=doc.get('length','short');style=doc.get('style','mixed')
    target,cap=PRESETS[preset]
    if style not in STYLES:raise ValueError('style')
    tasks=doc['tasks']
    if len(tasks)>256:raise ValueError('selection')
    p=story(doc);p.update(rescue=False,target=target,cap=cap,style=style,beats=[],lines=[],chapters=[])
    rows=tasks or [dict(title=doc.get('title'),detail=doc.get('goal'),status='planned')]
    seed=p['seed'];clips=p['beats'];n=max(8,round(target/5.65))
    assets=['graph','motion','palette','wave','stack','scope','layout','packets','queue','orbit','flipbook','exploded']
    choices={'mixed':assets,'technical':['graph','scope','packets','stack','exploded','wave'],'playful':['motion','queue','orbit','flipbook','exploded','palette'],'studio':['layout','wave','palette','flipbook','orbit']}
    def say(kind,line,label,ix,rule=None):
        r=rows[ix];line=plain(line,154)
        if not line:line='What would I check next?'
        label=plain(label,32) or 'Notes'
        if kind=='asset':kind=choices[style][(seed+len(clips)*5+ix)%len(choices[style])]
        if kind in assets and style!='mixed' and kind not in choices[style]:kind=choices[style][(ix+len(clips))%len(choices[style])]
        if kind=='chapter' and style!='technical' and ix%3!=2:kind='prop'
        if kind=='notes' and style!='technical' and ix%3==2:kind='prop'
        if kind=='code' and style=='studio':kind='layout'
        b=dict(voice=line,label=label.upper(),kind=kind,task=ix,topic=plain(r.get('title'),60) or p['subject'],
            workflow=plain(r.get('workflow'),64) or p['subject'],status=plain(r.get('status'),22).upper(),seed=seed+ix*577+len(clips)*71,
            depends=[plain(x,25) for x in (r.get('depends') or [])[:3] if plain(x,25)])
        if kind=='code':
            b['line']=len(p['lines']);p['lines'].append(rule or 'Compare(before, after);')
        clips.append(b)
    groups=[]
    for k,r in enumerate(rows):
        title=plain(r.get('title'),88).rstrip('.') or 'this change'
        summary=plain(r.get('summary'),460);goal=plain(r.get('detail'),250)
        status=plain(r.get('status'),22).lower()
        context=' '.join((title,summary,goal)).lower()
        lessons=[a for a in LESSONS if a[0] and re.search(r'\b(?:'+a[0]+')',context)] or [LESSONS[-1]]
        lesson=lessons[0];_,name,hook,how,check,visual,rule=lesson
        done=status in ('done','completed','complete','succeeded','applied')
        intro=(['Next up. ','The next piece was this. ','On to the other half. ','Here’s the job. '][k%4] if not done else ['Here’s what I worked on. ','Then I tackled this. ','Another change I made. ','I also worked on this. '][k%4])+title+'.'
        if status in ('paused','blocked','failed','interrupted','cancelled'):intro='Here’s where it got '+status+'. '+title+'.'
        beats=[('chapter',intro,title)]
        if summary:beats.append(('notes',re.split(r'(?<=[.!?])\s+',summary)[0],'Saved result' if done else 'Last update'))
        if goal and goal!=summary:beats.append((visual,['On paper, the goal was straightforward. ','What I wanted was this. ','My original plan? ','Here’s the idea. '][k%4]+goal,'The plan'))
        if not summary and not done:beats.append((visual,'This is still '+(status or 'a plan')+'. Here’s the question I’d use to test the idea.','In progress'))
        for j,(_,label,problem,mechanism,probe,scene,code) in enumerate(lessons):
            beats.extend([(scene,problem,label),('code' if scene in ('graph','packets','scope','stack') else 'asset',mechanism,label,code),('unity' if scene=='motion' and 'unity' in context else 'asset',probe,'What if?')])
            if not j:
                for line in re.split(r'(?<=[.!?])\s+',summary)[1:]:
                    if line:beats.append(('notes',line,'The details'))
                if r.get('depends'):beats.append(('graph','This part builds on '+', '.join(plain(x,40) for x in r['depends'][:3])+'.','Dependencies'))
                for stage in (r.get('stages') or [])[:3]:
                    if plain(stage,74):beats.append(('stack','Here’s the checkpoint I kept. '+plain(stage,74)+'.','Checkpoint'))
        groups.append(beats)
    first=rows[0];hook=plain(first.get('title'),68) or p['subject']
    opening=next((r[2] for r in LESSONS if re.search(r'\b(?:'+r[0]+')',(hook+' '+plain(first.get('summary'),160)).lower())), 'Where do I start?')
    say('cold',opening+' One sentence. Easy.',p['subject'],0)
    # Allocate shots across the entire selection. Dense cuts retain every selection in the chapter index.
    slots=n-2;last=len(rows)-1
    order=range(len(rows)) if len(rows)<=slots else [round(j*last/(slots-1)) for j in range(slots)]
    seen={opening}
    for pos,k in enumerate(order):
        size=slots//len(order)+(pos<slots%len(order));group=groups[k]
        p['chapters'].append(dict(shot=len(clips)+1,task=k,title=plain(rows[k].get('title'),90),workflow=plain(rows[k].get('workflow'),80)))
        if size>=2 and size<=4 and group[1][0]=='notes':
            group[0]=('chapter',group[0][1],group[0][2])
            group[1]=(next((x[0] for x in group[2:] if x[0] not in ('notes','chapter','code')),'graph'),group[1][1],group[1][2])
            if size>2:group[2]=next((x for x in group[2:] if x[1] not in seen and x[0]!=group[1][0]),group[2])
        if size==1 and len(group)>1 and group[1][0]=='notes':group=[('notes',plain(rows[k].get('title'),48)+'. '+group[1][1],'The change')]
        for j in range(size):
            if j<len(group) and group[j][1] not in seen:
                kind,line,label,*rule=group[j];seen.add(line)
                say(kind,line,label,k,*rule)
            else:
                i=(j+pos*3)%len(LENSES);label,a,b=LENSES[i]
                title=plain(rows[k].get('title'),46).rstrip('.')
                # Spread a sparse source into proposed experiments. Only evidence shots claim outcomes.
                q=(j//len(LENSES))%10
                variants=[a,b,'For '+title+', '+a[0].lower()+a[1:],
                    'Here’s my '+label.lower()+' experiment. '+b,
                    'Before I call this done, '+LENSES[(i+3)%len(LENSES)][1].lower()+' '+b,
                    a+' '+LENSES[(i+9)%len(LENSES)][2], 'Back to '+title+'. '+b,
                    a+' '+LENSES[(i+1)%len(LENSES)][2], 'One last thought on '+label.lower()+'. '+a,
                    b+' '+LENSES[(i+5)%len(LENSES)][1]]
                line=next((variants[(q+h)%10] for h in range(10) if variants[(q+h)%10] not in seen),variants[q])
                seen.add(line);say('gag' if j%11==7 and style in ('mixed','playful') else 'asset',line,label,k)
    outro=(f'{p["done"]} of the {len(tasks)} tasks I picked '+('is' if p["done"]==1 else 'are')+' marked done.' if len(tasks)>1 else
           'That task is marked done.' if p['done'] else 'I’ve still got work to do.')
    say('end',outro+' So much for one sentence.','One sentence?',last)
    # A writer may improve the dialogue, but cannot modify progress or select sources.
    draft=doc.get('dialogue')
    if isinstance(draft,list):
        for b,v in zip(clips[:-1],draft):
            if isinstance(v,str) and 3<=len(v)<=146 and plain(v,146):b['voice']=plain(v,146)
    # Keep complete thoughts and the setup for the callback. If a writer
    # supplied its own opening, don't assume it made the same joke.
    if 'one sentence' not in clips[0]['voice'].lower():
        clips[-1]['voice']=outro+' Now, what would break it?'
    for i,b in enumerate(clips):
        budget=min(98 if i==0 else 88,(cap//len(clips))-15)
        line=b['voice']
        if len(line)>budget:
            stop=max((m.end() for m in re.finditer(r'[.?!](?=\s)',line[:budget+1]) if 28<=m.end()<=budget),default=0)
            if stop:line=line[:stop]
        b['voice']=plain(line,budget) or b['label']
    p['index']=[dict(workflow=plain(t.get('workflow'),80),title=plain(t.get('title'),96),status=plain(t.get('status'),22)) for t in tasks]
    return p

MEDIA_LABELS={'play':'UNITY   /   GAME VIEW','replay':'UNITY   /   PLAYTEST STILLS',
              'camera':'UNITY   /   EDITOR CAMERA','material':'GAME MATERIAL   /   UNITY PREVIEW',
              'mesh':'GAME MESH   /   PREVIEW LIGHTING','art':'PROJECT ART'}
def material_image(base,digest):
    if not re.fullmatch('[0-9a-f]{64}',digest):raise ValueError('frame digest')
    path=base/(digest+'.jpg')
    if path.resolve()!=path or path.stat().st_size>4194304:raise ValueError('frame file')
    import io
    raw=path.read_bytes()
    if sha(raw)!=digest:raise ValueError('changed frame')
    with Image.open(io.BytesIO(raw),formats=['JPEG','PNG']) as im:
        if im.width*im.height>20_000_000 or min(im.size)<24:raise ValueError('dimensions')
        im.thumbnail((1280,720))
        if 'A' in im.getbands() or 'transparency' in im.info:
            layer=im.convert('RGBA')
            backdrop=Image.new('RGB',im.size,'#1d202a')
            backdrop.paste(layer,mask=layer.getchannel('A'));return backdrop
        return im.convert('RGB')

def choose_media(plan,base):
    # Only digest-named frames prepared for this cut are eligible. The script
    # and workflow text can never supply a path or cause a network request.
    p=base/'media.json'
    if p.resolve()!=p or not p.is_file() or p.stat().st_size>65536:return
    try:media=json.loads(p.read_bytes())
    except (ValueError,OSError):return
    if not isinstance(media,list):return
    seen=set();accepted=[]
    for m in media[:12]:
        try:
            kind=m['kind'];task=m['task'];keys=m['frames']
            if kind not in MEDIA_LABELS or type(task)!=int or not 0<=task<max(1,plan['total']):continue
            if not isinstance(keys,list) or not 0<len(keys)<=60 or keys[0] in seen:continue
            seconds=float(m.get('seconds',4))
            if not 0<seconds<=60:continue
            for j,key in enumerate(keys):
                frame_image=material_image(base,key)
                # Empty blockout cameras often have a flat floor and sky. A little
                # JPEG noise should not make those useful gameplay evidence.
                if kind in ('camera','play','replay') and j==len(keys)//2:
                    sample=frame_image.resize((80,45))
                    if len({tuple(n//24 for n in c) for c in sample.get_flattened_data()})<14:raise ValueError('empty view')
            seen.add(keys[0])
            accepted.append(dict(kind=kind,task=task,frames=keys,title=plain(m.get('title'),56),seconds=seconds))
        except (OSError,ValueError,KeyError,AttributeError,TypeError,Image.DecompressionBombError):continue
    used=set()
    for item in sorted(accepted,key=lambda m:['play','replay','art','mesh','material','camera'].index(m['kind'])):
        possible=[i for i,b in enumerate(plan['beats']) if b.get('task')==item['task'] and i not in used and b['kind'] not in ('cold','end')]
        if not possible:continue
        i=min(possible,key=lambda n:0 if plan['beats'][n]['kind'] in ('unity','chapter','notes','layout') else 1)
        used.add(i);b=plan['beats'][i];b['media']=item;b['kind']='footage'
    plan['mediaShots']=len(used)

@lru_cache(maxsize=3)
def fitted_frame(folder,key,full):
    src=material_image(Path(folder),key)
    w,h=(W,H) if full else (825,466)
    ratio=min(w/src.width,h/src.height)
    return src.resize((max(1,round(src.width*ratio)),max(1,round(src.height*ratio))),Image.Resampling.LANCZOS)

def show_media(img,plan,b,t,span):
    m=b['media'];kind=m['kind'];keys=m['frames']
    full=kind in ('play','replay','camera')
    rate=t/max(.1,m['seconds']) if kind=='play' else t/span
    key=keys[min(len(keys)-1,int(len(keys)*rate))]
    src=fitted_frame(plan['_folder'],key,full);d=ImageDraw.Draw(img)
    if full:
        img.paste(src,((W-src.width)//2,(H-src.height)//2))
        box(d,32,27,590,73,12,INK)
        text(d,54,50,MEDIA_LABELS[kind],19,ACID,'mono','lm')
        text(d,54,79,m['title'] or b['topic'],17,PAPER,'normal','lm',limit=536)
        if kind=='play' and t>m['seconds']:text(d,1217,62,'FREEZE FRAME',19,HONEY,'mono','rm',stroke=2)
    else:
        for x in range(0,W,46):d.line((x,0,x,H),'#22283c',1)
        for y in range(0,H,46):d.line((0,y,W,y),'#22283c',1)
        box(d,62,108,620,449,18,'#24283b',PAPER,3)
        # Artwork is letterboxed. The camera never distorts the source asset.
        from PIL import ImageOps
        pic=ImageOps.contain(src,(584,414))
        img.paste(pic,(372-pic.width//2,332-pic.height//2))
        text(d,720,183,MEDIA_LABELS[kind],20,ACID,'mono','lm',limit=495)
        import textwrap
        for j,line in enumerate(textwrap.wrap(m['title'] or b['topic'],21)[:3]):
            text(d,720,247+j*56,line,42,PAPER,'heavy','lm',limit=492)
        d.line((720,433,720+460*smooth(t/span*2),433),HONEY,5)
        text(d,720,470,b['workflow'],23,GRAY,'normal','lm',limit=474)
        cursor(d,*track(1100,540,624,431,t/max(.3,span*.7)),t,span*.7)
    return img

def illustration(img,b,t,u):
    # Every take is drawn from geometry. No remote assets, screen capture or recorded input.
    d=ImageDraw.Draw(img);seed=b['seed'];kind=b['kind'];rng=random.Random(seed)
    accent=[ACID,SKY,HONEY,VIOLET,CORAL][seed%5];other=[VIOLET,CORAL,SKY,ACID,HONEY][seed%5]
    bg=['#202439','#1d3041','#1b3434','#30243c'][seed%4]
    d.rectangle((0,0,W,H),bg)
    for x in range(0,1290,36):
        for y in range(0,720,36):oval(d,x,y,1,1,'#455063')
    text(d,73,61,b['workflow'].upper(),21,accent,'mono','lm',limit=816)
    text(d,1208,61,b['status'] or 'PLAN',21,PAPER,'mono','rm',limit=293)
    d.line((72,95,1208,95),'#667083',2)
    text(d,73,151,b['label'],44,PAPER,'heavy','lm',limit=1090)
    x0=165;y0=378;v=smooth(u*1.55)
    if kind=='prop':
        # A little miniature stage. The task topic drives the cutaway and the
        # motion. The drawing stays marked as an illustration.
        scene=(b['topic']+' '+b['voice']).lower()
        oval(d,327,487,242,46,'#121927')
        bot(d,295,475,90,t,.43+.23*sin(t),other,35*abs(sin(t*3)))
        if re.search(r'music|sound|audio|piano',scene):
            for j in range(10):
                x=596+j*55;h=80*abs(sin(t*5+j*.6))
                box(d,x,375-h,45,111+h,8,PAPER if j%3 else accent,INK,3)
                if j%3:box(d,x-15,300-h,31,93,5,INK)
        elif re.search(r'save|inventory|slot|pickup|item',scene):
            for j in range(8):
                x=650+(j%4)*142;y=290+(j//4)*141
                box(d,x-61,y-61,123,123,17,INK,accent if j==int(8*u) else GRAY,4)
                if j<=int(8*u):
                    for face,poly in cuboid(d,(0,0,0),(1.4,1.4,1.4),t+j,(x,y),34,.55):
                        d.polygon(poly,[other,HONEY,SKY][face%3],outline=INK,width=3)
        else:
            for j in range(3):
                x=674+j*190;y=383+38*sin(t*3+j*1.7)
                for face,poly in cuboid(d,(0,0,0),(1.4,1.2+.5*(j%2),1.4),t*.96+j,(x,y),64,.45):
                    d.polygon(poly,[accent,other,PAPER][(face+2*j)%3],outline=INK,width=4)
            if .38<u<.8:zap(d,863,274,(u-.38)*3.1,81)
        text(d,640,548,b['topic'],30,PAPER,'heavy',limit=1080)
    elif kind in ('chapter','notes','layout'):
        x=93+int(42*(1-smooth(u*6)))
        box(d,x,221,1086,309,21,INK,accent,3)
        import textwrap
        for j,line in enumerate(textwrap.wrap(b['voice'] if kind=='notes' else b['topic'],43)[:4]):
            text(d,x+54,279+j*61,line,39,accent if j==0 else PAPER,'heavy','lm',limit=953)
        d.line((x+54,503,x+54+924*v,503),other,6)
        cursor(d,*track(1176,174,x+350,483,u/.62),t,.62)
    elif kind in ('graph','packets','queue'):
        nodes=(b['depends'][:2]+[b['topic']]) if kind=='graph' and b['depends'] else ['Start',b['label'],'Result?']
        for j in range(len(nodes)):
            x=239+800*j/(len(nodes)-1)
            if j:
                prev=x-800/(len(nodes)-1)
                d.line((prev+120,361,x-120,361),GRAY,5)
                for m in range(1 if kind=='graph' else 3):
                    dot=prev+120+(x-prev-240)*((u*1.7-m*.28)%1)
                    oval(d,dot,361,13,13,[accent,other,PAPER][m])
            dy=13*math.sin(t*3+j);box(d,x-124,297+dy,248,128,19,INK,accent if v>=j*.39 else GRAY,4)
            text(d,x,361+dy,nodes[j],29,PAPER,limit=222)
            text(d,x,472,'0'+str(j+1),24,accent,'mono')
    elif kind=='wave' or kind=='scope':
        box(d,95,214,1090,303,21,INK)
        for j in range(2):
            ph=rng.uniform(0,4);amp=rng.uniform(26,53);freq=rng.randint(3,8)
            d.line([(x,286+144*j+amp*sin((x/1000*freq*pi)+ph+t*2)*cos(x*.032+t)) for x in range(137,1140,3)],(accent,other)[j],5)
        d.line((137+995*u,220,137+995*u,510),PAPER,4)
    elif kind in ('motion','flipbook'):
        for j in range(6):
            x=164+j*187
            if kind=='flipbook':box(d,x-78,234,155,261,12,INK,accent if int(u*12)%6==j else GRAY,3)
            bot(d,x,450,47,j*.27+t*.26,.22+j*.17,accent if j==int(u*12)%6 else other,88*sin(j*pi/5),.11*sin(j+t))
    elif kind=='palette':
        for j in range(8):
            c=[accent,PAPER,SKY,VIOLET,HONEY,CORAL,ACID,'#657285'][(j+seed)%8]
            y=245+32*sin(t*3+j*.9)
            box(d,100+j*136,y,120,207,23,c);text(d,160+j*136,y+246,c,18,PAPER,'mono')
        cursor(d,*track(163,289,1004,416,u),t,.75)
    else:
        for j in range(7):
            a=j*pi*2/7+t*.8
            x=640+342*cos(a) if kind=='orbit' else 640+sin(a)*164*smooth(u*2) if kind=='exploded' else 640
            y=362+118*sin(a) if kind=='orbit' else 370+(j-3)*(33+20*sin(pi*u))
            for face,poly in cuboid(d,(0,0,0),(1.7 if kind=='orbit' else 4,.62,1.6),t*.54+j*.14,(x,y),42,.4):
                d.polygon(poly,[accent,other,PAPER][(face+j)%3],outline=INK,width=3)
    text(d,70,676,'ILLUSTRATION   /   '+b['topic'].upper(),16,GRAY,'mono','lm',limit=992)
    return img

# Keep voice IDs and all provider parameters out of untrusted workflow evidence.
MODEL='eleven_v4'
SOURCE='ElevenLabs v4'
VOICES={'liam':'TX3LPaxmHKxFdv7VOQHJ','laura':'FGY2WhTYpPnrIDTdsKH5',
        'george':'JBFqnCBsd6RMkjVDRZzb','alice':'Xb7hH8MSUJpSbSDYk0k2'}
SETTINGS={'stability':.5,'similarity_boost':.75}
def delivery(plan,choice='auto'):
    style=plan.get('style','mixed')
    if choice=='auto':
        choice={'technical':'alice','playful':'laura','studio':'george',
                'mixed':'george' if plan.get('target',0)>=480 else 'liam'}[style]
    if choice not in VOICES:raise ValueError('unknown narrator')
    beats=plan['beats']
    last=-5;prev=''
    for i,b in enumerate(beats):
        # Tags belong to the performance script only. Never echo a writer's stage directions.
        line=' '.join(re.sub(r'\[[^]]*\]',' ',b['voice']).split())
        if not line or re.search(r'[\[\]<>]',line):raise ValueError('invalid line')
        if line[-1] not in '.?!…':line+='.'
        b['voice']=line
        kind=b['kind'];cue=''
        if not i:
            cue='curious' if '?' in line or style=='technical' else 'excited'
        elif i==len(beats)-1:
            cue='wryly' if 'one sentence' in line else 'warmly'
        elif i-last>=2:
            if re.search(r'\b(failed|blocked|interrupted|went wrong|broke)\b',line,re.I):cue='concerned'
            elif kind=='gag':cue='deadpan' if style!='playful' else 'mischievously'
            elif '?' in line:cue='curious' if prev!='curious' else 'thoughtfully'
            elif re.search(r'\b(finally|it worked|nailed it|we did it)\b',line,re.I):cue='relieved'
            elif line.endswith('!'):cue='surprised'
            elif kind=='code' and i-last>=3:cue='thoughtfully'
            elif i-last>=4 and kind in ('motion','unity','play','replay'):cue='excited'
            elif i-last>=6:cue='conversationally'
        if cue and cue==prev and i<len(beats)-1:cue=''
        if cue:last,prev=i,cue
        b['delivery']=cue
    plan['narration']=dict(model=MODEL,narrator=choice,voice_id=VOICES[choice],settings=dict(SETTINGS))
    return VOICES[choice]

def performance(b):
    return ('['+b['delivery']+'] ' if b.get('delivery') else '')+b['voice']

def batches(plan):
    # Check the full authorization including cues and separators BEFORE any provider call.
    groups=[];size=total=0
    for b in plan['beats']:
        n=len(performance(b))
        if n>1600:raise ValueError('line too long')
        if not groups or size+n+2>1600:groups.append([]);size=0
        if groups[-1]:size+=2;total+=2
        size+=n;total+=n;groups[-1].append(b)
    if not groups or total>plan.get('cap',1600):raise ValueError('voice limit')
    return groups

def timed_audio(plan,work,mode,key,voice):
    if mode!='narrate' or not key or voice not in VOICES.values():raise ValueError('v4 narration required')
    beats=plan['beats'];duration=plan['target'];parts=[]
    for j,group in enumerate(batches(plan)):
        sub=work.parent/f'narration-{j+1:02d}'/'audio';sub.mkdir(parents=True,exist_ok=True)
        pcm,cuts,source=eleven({'beats':group},sub,key,voice)
        if source!=SOURCE or len(cuts)!=len(group)+1:raise ValueError('v4 narration missing')
        parts.extend(pcm[round(a*24000)*2:round(z*24000)*2] for a,z in zip(cuts,cuts[1:]))
    # Preserve the recorded cadence. Allocate any spare time to visual holds.
    # When a read is slightly long, use one bounded, pitch-preserving correction.
    measured=[len(p)/48000 for p in parts]
    raw=sum(measured)
    ratio=1.0 if raw<=duration else raw/duration*1.008
    if ratio>1.10:raise ValueError('voice too long for this cut')
    holds=[max(.25, min(2.,len(b['voice'].split())/2.6-v+.55)) for b,v in zip(beats,measured)]
    spare=max(0,duration-raw/ratio);total=sum(holds)
    out=bytearray();bounds=[0.];clock=0.
    for b,part,seconds,hold in zip(beats,parts,measured,holds):
        clock+=seconds/ratio+spare*hold/total
        end=round(clock*24000)
        if ratio!=1.0:
            part=run([FF,'-v','error','-f','s16le','-ac','1','-ar','24000','-i','-', '-af',f'atempo={ratio:.6f}','-f','s16le','-'],input=part,stdout=subprocess.PIPE).stdout
            if b.get('spoken'):
                b['spoken']=[(w,t/ratio) for w,t in b['spoken']];b['out']/=ratio
        out.extend(part)
        out.extend(bytes(max(0,end*2-len(out))))
        bounds.append(len(out)/48000)
    if len(out)!=duration*48000:raise ValueError('narration would be clipped')
    run([FF,'-v','error','-y','-f','s16le','-ar','24000','-ac','1','-i','-',str(work.parent/'narration.mp3')],input=out)
    return out,bounds,SOURCE

def run(args,**kw):
    return subprocess.run(args,stderr=subprocess.PIPE,check=True,timeout=kw.pop('timeout',90),**kw)
def audio_pcm(path):
    return run([FF,'-v','error','-i',str(path),'-ac','1','-ar','24000','-f','s16le','-'],stdout=subprocess.PIPE).stdout
def word_times(beats,align,duration):
    # The timestamp API can retain or omit the non-spoken tags. Match every
    # spoken character, tolerating only known cues and whitespace differences.
    text=''.join(align['characters'])
    starts=align['character_start_times_seconds'];ends=align['character_end_times_seconds']
    if len(text)!=len(starts) or len(text)!=len(ends):raise ValueError('incomplete alignment')
    if not all(0<=s<=e<=duration+.25 for s,e in zip(starts,ends)):raise ValueError('bad timing')
    at=0;rows=[]
    for b in beats:
        while at<len(text) and text[at].isspace():at+=1
        boundary=at
        cue='['+b.get('delivery','')+']'
        if b.get('delivery') and text.startswith(cue,at):at+=len(cue)
        words=[]
        for w in b['voice'].split():
            while at<len(text) and text[at].isspace():at+=1
            if not text.startswith(w,at):raise ValueError('misaligned narration')
            words.append((w.lower().strip('.,?!…'),starts[at]))
            at+=len(w)
        rows.append((starts[boundary],words,ends[at-1]))
    if text[at:].strip():raise ValueError('extra narration')
    bounds=[0.]+[row[0] for row in rows[1:]]+[duration]
    if any(not (.35<b-a<30) for a,b in zip(bounds,bounds[1:])):raise ValueError('timing')
    for beat,start,(_,words,stop) in zip(beats,bounds,rows):
        beat['spoken']=[(w,max(0,t-start)) for w,t in words];beat['out']=stop-start
    return bounds

def eleven(plan,work,key,voice):
    if not key or voice not in VOICES.values():raise ValueError('v4 voice')
    script='\n\n'.join(map(performance,plan['beats']))
    if not script or len(script)>1600:raise ValueError('script length')
    body=json.dumps({'text':script,'model_id':MODEL,'voice_settings':SETTINGS},sort_keys=True).encode()
    api='https://api.elevenlabs.io'
    if key.startswith('mags-session-'):
        port=os.environ.get('MAGS_PROVIDER_PORT','')
        if not re.fullmatch('mags-session-[a-f0-9]{64}',key) or not re.fullmatch('[1-9][0-9]{0,4}',port) or int(port)>65535:
            raise ValueError('unavailable narration session')
        api='http://127.0.0.1:'+port
    req=urllib.request.Request(api+'/v1/text-to-speech/'+voice+'/with-timestamps?output_format=mp3_44100_128',
        data=body,headers={'xi-api-key':key,'Content-Type':'application/json'})
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self,*a,**kw):return None
    ctx=ssl.create_default_context()
    if sys.platform=='darwin' and Path('/etc/ssl/cert.pem').is_file():ctx.load_verify_locations('/etc/ssl/cert.pem')
    op=urllib.request.build_opener(NoRedirect(),urllib.request.HTTPSHandler(context=ctx),
        urllib.request.ProxyHandler({}) if key.startswith('mags-session-') else urllib.request.ProxyHandler())
    response=work.parent/'voice-timing.json'
    fingerprint=sha(('https://api.elevenlabs.io'+req.selector).encode()+b'\0'+body)
    if response.exists():
        receipt=json.loads(response.read_bytes())
        if receipt.get('request')!=fingerprint:raise ValueError('unrelated voice receipt')
        data=receipt['result']
    else:
        # One-shot marker also protects an interrupted request whose billing status is unknown.
        with (work.parent/'voice-request').open('x') as marker:marker.write(fingerprint)
        with op.open(req,timeout=150) as r:data=json.loads(r.read(12_000_000))
        save(response,json.dumps(dict(request=fingerprint,result=data)).encode())
    track=work/'voice.mp3'
    track.write_bytes(base64.b64decode(data['audio_base64'],validate=True))
    pcm=audio_pcm(track)
    if not pcm or not any(pcm):raise ValueError('empty narration')
    bounds=word_times(plan['beats'],data['alignment'],len(pcm)/48000.)
    return pcm,bounds,SOURCE
def mix(pcm,events,total,path):
    sr=24000; a=array.array('h',pcm)
    a.extend([0]*max(0,int(total*sr)-len(a)))
    rng=random.Random(43)
    # Leave room around the joke. The room tone, bell and reaction take over.
    hush=[(start,hz) for start,fx,hz in events if fx=='silence']
    events=[r for r in events if r[1]!='silence']
    for beat in range(int(total*4)):
        tm=beat*.25
        if any(left<=tm<=right for left,right in hush):continue
        if beat%8 in (0,3,5):events.append((tm,'bass', [98,146.83,123.47,110,110,164.8,130.81,123.47][beat//2%8]))
        if beat%8==4:events.append((tm,'brush',178))
        if beat%8 in (3,6):events.append((tm,'pluck', [659,493,587,440][beat//4%4]))
    for start,fx,hz in events:
        length,vol={'tap':(.042,1750),'snap':(.16,5400),'zip':(.22,2000),'bass':(.25,870),'pluck':(.13,700),'boing':(.38,3400),'bell':(.85,2900),'brush':(.11,620),'piano':(1.34,2300),'fall':(.31,4600),'whip':(.24,2150)}[fx]
        at=int(start*sr)
        for j in range(min(int(sr*length),len(a)-at)):
            t=j/sr;u=t/length
            if fx=='brush':v=rng.uniform(-1,1)
            elif fx=='fall':v=sin(2*pi*(184*t-244*t*t))+.31*rng.uniform(-1,1)*math.exp(-t*18)
            elif fx=='whip':v=sin(2*pi*(230*t+1300*t*t))*sin(u*pi)
            elif fx in ('bell','piano'):
                v=sin(2*pi*hz*t)+.38*sin(2*pi*2.008*hz*t)+.19*sin(2*pi*(3.7 if fx=='bell' else 3)*hz*t)
                v*=min(1,t*190)
            elif fx=='tap':v=(rng.random()-.5)*1.3+sin(2*pi*hz*t)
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
def cuboid(draw,center,dims,ang,base,scale,pitch=.39,roll=0):
    x,y,z=center;w,h,l=dims;pts=[]
    for i in range(8):
        a=x+(1 if i&1 else -1)*w/2;b=y+(1 if i&2 else -1)*h/2;c=z+(1 if i&4 else -1)*l/2
        if roll:
            a,b=a*cos(roll)+(b-1.02)*sin(roll),1.02+(b-1.02)*cos(roll)-a*sin(roll)
        px=a*cos(ang)+c*sin(ang);pz=c*cos(ang)-a*sin(ang)
        pts.append((base[0]+px*scale,base[1]-(b*cos(pitch)-pz*sin(pitch))*scale,pz*cos(pitch)+b*sin(pitch)))
    faces=[(0,1,3,2),(4,6,7,5),(0,2,6,4),(1,5,7,3),(2,3,7,6),(0,4,5,1)]
    for j in sorted(range(6),key=lambda i:sum(pts[k][2] for k in faces[i])):
        yield j,[(int(pts[k][0]),int(pts[k][1])) for k in faces[j]]
def bot(d,x,y,s,t,ang=.34,c=CORAL,jump=0,roll=0):
    base=(x,y-jump)
    oval(d,x,y+7,s*.92,s*.19,'#202633')
    def block(px,py,pz,w,h,l,col):
        rgb=tuple(bytes.fromhex(col[1:]))
        for j,pts in cuboid(d,(px,py,pz),(w,h,l),ang,base,s,roll=roll):
            col2=tuple(min(255,int(a*[.79,1,.59,.76,1.21,.5][j])) for a in rgb)
            d.polygon(pts,col2)
    for side in [-1,1]:
        step=sin(t*10)*side*max(0,cos(roll))
        block(side*.37,.27+.1*max(0,step),.09+step*.15,.49,.37,.69,'#393454')
    bob=math.sin(9*t)*.045*max(0,cos(roll))
    for side in [-1,1]:block(side*.83,1.04+bob+.22*sin(t*7+side),.08,.29,.52,.42,'#ffb633')
    block(0,1.14+bob,0,1.4,1.29,1.06,c)
    block(0,1.19+bob,.54,1.12,.65,.1,'#172038')
    for side in [-1,1]:block(side*.24,1.2+bob,.61,.14,.042 if t%3.2<.1 or roll>1 else .27,.08,'#e2ff94')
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
VIOLET='#b07aff'
HONEY='#ffd55d'
def marker(d,x,y,string,size=42,color=PAPER,rotation=-6):
    # A grease-pencil annotation, drawn on a separate sheet so the letters sit at an angle.
    try:f=ImageFont.truetype('/System/Library/Fonts/Supplemental/ChalkboardSE.ttc',size,index=2)
    except OSError:f=font(size)
    w=int(f.getlength(string))+40
    im=Image.new('RGBA',(w,size*2));q=ImageDraw.Draw(im)
    q.text((w//2,size),string,font=f,fill=color,anchor='mm',stroke_width=4,stroke_fill=INK)
    im=im.rotate(rotation,expand=True,resample=Image.Resampling.BICUBIC)
    d._image.paste(im,(int(x-im.width/2),int(y-im.height/2)),im)
def scribble(d,points,color=PAPER,width=6):
    for tint,b in [(INK,width+5),(color,width)]:
        d.line(points,tint,b,joint='curve')
        p=points[-1];a=math.atan2(p[1]-points[-2][1],p[0]-points[-2][0])
        for c in (-.52,.59):d.line([p,(p[0]-32*cos(a+c),p[1]-32*sin(a+c))],tint,b)
def zap(d,x,y,age,radius=90):
    if not 0<age<.4:return
    z=age/.4
    for j in range(11):
        a=j*2*pi/11;v=radius*(1+.23*sin(5*j))
        d.line([(x+cos(a)*v*(.34+z),y+sin(a)*v*(.34+z)),
                (x+cos(a)*v*(.73+.62*z),y+sin(a)*v*(.73+.62*z))],PAPER if j%2 else HONEY,max(1,int(9*(1-z))))
@lru_cache(maxsize=4)
def roof(seed,night=False):
    pic=Image.new('RGB',(W,H));d=ImageDraw.Draw(pic);rng=random.Random(seed)
    top=(104,84,172) if not night else (36,42,81);edge=(255,171,115) if not night else (99,127,161)
    for i in range(346):
        a=i/346
        d.line((0,i,W,i),tuple(int(x*(1-a)+y*a) for x,y in zip(top,edge)))
    oval(d,1004,217,146,146,'#ffdfa1' if not night else '#d3dbeb')
    for j in range(16):
        x=rng.randrange(1400);y=rng.randrange(45,270)
        box(d,x,y,rng.randrange(50,210),rng.randrange(3,9),3,'#efa18a' if not night else '#7088ad')
    for layer in range(3):
        x=-15
        while x<W:
            w=rng.randint(44,166);h=rng.randint(43,175)-layer*17
            c=(['#a47092','#735984','#454572'] if not night else ['#4e5c89','#343962','#272e50'])[layer]
            d.rectangle((x,351-h,x+w,350),c)
            if rng.random()<.7:d.rectangle((x+7,351-h-18,x+24,351-h),c)
            if layer==1:
                for k in range(x+12,x+w-7,16):
                    for y in range(369-h,325,23):
                        if rng.random()<.33:d.rectangle((k,y,k+5,y+9),'#ffcc8a')
            x+=w+3
    for offset in (9,22,66):
        d.line([(x,offset+87*math.sin(x/325)+x*.03) for x in range(0,1300,24)],'#433557',4)
    for x in (48,1190):
        d.rectangle((x,23,x+15,357),'#2d294b');d.rectangle((x-33,55,x+44,64),'#2d294b')
    d.rectangle((0,327,W,H),'#4b4c70');d.rectangle((0,321,W,340),'#272746');d.rectangle((0,320,W,324),'#ffa286')
    for j in range(-5,7):
        d.line((640+j*114,341,640+j*425,722),'#353956',3)
    for y in (361,398,464,579,693):d.line((0,y,W,y),'#383858',3)
    for i in range(400):
        x=rng.randint(0,W);y=rng.randint(353,H)
        d.line((x,y,x+rng.randint(2,12),y),'#626584',2)
    for i in range(-2,17):
        x=i*89;d.polygon([(x,553),(x+43,553),(x+84,577),(x+37,577)],'#e3ad57' if i%2 else '#393952')
    return pic
def waiting(d,t,u,end,plan):
    # The ticket machine is a prop built for the video, never a game asset.
    d.rectangle((0,0,W,H),'#92b7ad');d.rectangle((0,295,W,512),'#4c7777')
    d.rectangle((0,490,W,H),'#d8c29c')
    for j in range(-4,13):
        d.line((j*158,491,j*158+(j-4)*100,720),'#bda783',3)
    for y in (526,596,711):d.line((0,y,W,y),'#bda783',3)
    d.rectangle((0,284,W,303),'#e6d6b4')
    for x in (46,1057):
        box(d,x,56,183,170,3,'#67594e')
        box(d,x+9,65,165,152,2,'#f7ecd3')
        if x<450:
            oval(d,x+90,140,55,55,None,CORAL,9)
            text(d,x+90,140,'!',69,CORAL)
        else:
            for j in range(5):d.line((x+35,101+j*18,x+148-15*(j%2),101+j*18),'#5a7e73',6)
    box(d,416,44,448,205,15,'#496364')
    box(d,401,31,448,205,15,INK,'#ebdfc1',6)
    text(d,625,72,'NOW SERVING',31,'#ffedce','mono')
    text(d,625,157,'02' if end else '01',115,'#fc6448','mono')
    for x in range(92,1260,184):
        d.line((x-54,414,x-66,542),'#3b4255',11);d.line((x+36,414,x+53,542),'#3b4255',11)
        box(d,x-76,321,141,114,21,'#414a77',INK,5);box(d,x-81,427,158,38,11,'#6572a4',INK,5)
    for j,col in enumerate([SKY,VIOLET,'#ffb228','#80dc72',CORAL if end else '#f875ae','#ffb228',SKY]):
        x=92+j*184;z=clip((t-.047*j)/.32);y=510+357*(1-z)**2 if not end else 510
        bot(d,x,y,84,t*.18+j,.05+.24*sin(j+1),col)
    for x in (77,411,746,1081,1245):
        if x<1200:
            span=min(335,1245-x)
            d.line([(x+v,488+39*sin(pi*v/span)) for v in range(0,span+1,4)],'#952a3a',14)
        d.line((x,462,x,572),'#403b4d',16);oval(d,x,459,19,19,HONEY,INK,4);oval(d,x,576,40,9,INK)
    if end:
        x=914;y=503-24*smooth((u-.36)/.2)
        box(d,x-63,y-42,126,82,4,'#fff2cc',INK,4)
        text(d,x,y,'#83',41,INK,'mono')
        if u>.38:
            marker(d,1104,181,'again?!',45,HONEY,-12)
            scribble(d,[(1082,227),(1048,254),(993,272),(927,282)])
def memorial(d,t):
    d.rectangle((0,0,W,H),'#30363b')
    for j in range(15):
        x=j*94
        d.polygon([(x-88,471),(x,17+32*sin(j)),(x+88,471)],'#3c444c' if j%2 else '#444d55')
    d.rectangle((0,461,W,H),'#222931')
    oval(d,649,502,414,39,'#181d27')
    box(d,430,35,422,457,8,'#9e8752',INK,8);box(d,452,57,378,413,3,'#ded1ad')
    box(d,466,70,350,388,3,'#62697a')
    bot(d,644,395,132,.5,.2,'#bdbab3')
    d.line((708,56,833,195),INK,28)
    for side in [-1,1]:
        x=641+side*331
        for j in range(9):
            a=j*.7;px=x+90*sin(a);py=370+62*cos(a)
            d.line((x,535,px,py),'#718b70',9)
            for n in range(6):oval(d,px+20*sin(n*pi/3),py+20*cos(n*pi/3),14,14,'#e0ddd2')
            oval(d,px,py,10,10,HONEY)
        box(d,x-40,452,80,92,8,'#88828a')
        xx=x-side*86
        box(d,xx,457,31,90,3,'#ecdfba');oval(d,xx+15,439+4*sin(t*9),8,17,HONEY)
    box(d,485,439,311,81,6,INK,'#bca675',3);text(d,640,479,'S T E V E',39,'#ffedc1')
    for n in range(52):
        x=(n*323-int(100*t))%1423;y=(n*157+int(620*t))%800;d.line((x,y,x-4,y+28),'#778599',2)
def street(d,plan,t):
    d._image.paste(roof(plan['seed']))
    d.line((90,524,289,390,924,390,1170,524),PAPER,4)
    d.line((121,507,1138,507),'#f5e8cb',4)
def beat_time(b,word,default):
    return next((v for w,v in b.get('spoken',[]) if w==word),default)
def punch(img,amount,x=640,y=360):
    if amount<=1.001:return img
    w,h=round(W/amount),round(H/amount)
    left=round(clip((x-w/2)/(W-w))*(W-w));top=round(clip((y-h/2)/(H-h))*(H-h))
    return img.crop((left,top,left+w,top+h)).resize((W,H),Image.Resampling.BILINEAR)
def sketch(d,plan,i,t,span,keys):
    # An editor replay. Line numbers stay anchored through the typing, scroll and mouse release.
    d.rectangle((0,0,W,H),'#171b25')
    d.rectangle((0,0,1279,59),'#252a37')
    d.rectangle((0,57,92,720),'#202430');d.rectangle((0,120,1280,124),'#10131a')
    for n,c in enumerate([CORAL,HONEY,'#61ca83']):oval(d,34+n*28,29,8,8,c)
    for j in range(3):d.line((29,91+10*j,59,91+10*j),GRAY,3)
    oval(d,41,184,14,14,None,GRAY,3);d.line((52,195,66,210),GRAY,4)
    for a in ((31,256),(31,290),(59,265)):oval(d,*a,6,6,None,GRAY,3)
    d.line((31,262,31,284),GRAY,3);d.line((31,278,59,278,59,271),GRAY,3)
    d.line((29,346,29,381,62,363,29,346),GRAY,4)
    name='Rescue' if plan['rescue'] else 'Feature'
    text(d,644,29,name+'    /    '+plan['subject'][:32],21,GRAY,'normal')
    box(d,93,58,377,62,2,'#171b25')
    text(d,124,91,'C#',22,'#73db9c','mono','lm')
    text(d,179,91,name+'Rules.cs',24,PAPER,'normal','lm')
    d.line((95,60,466,60),SKY,3)
    text(d,1025,90,'REPLAY  /  PSEUDOCODE',16,GRAY,'mono')
    num=38 if i==2 else 82
    for j in range(5):text(d,159,183+j*85,str(num+j),30,'#7b8296','mono','rm')
    text(d,217,183,'// '+plan['beats'][i]['label'].lower(),34,'#8db491','mono','lm')
    text(d,217,268,'void',37,SKY,'mono','lm')
    text(d,331,268,('TryRescue()' if i==2 and plan['rescue'] else 'UpdateRules()')+' {',37,'#fbdb87','mono','lm')
    d.rectangle((175,316,1279,389),'#232b3c');d.line((218,309,218,394),'#4d5669',2)
    line=plan['lines'][plan['beats'][i].get('line',0)];n=sum(a<t for a in keys);prefix=line[:n]
    ft=min(39,int(914/max(1,font(39,'mono').getlength(line))*39))
    x=283
    for piece in re.findall(r'\w+|\W+',prefix):
        tint='#e298ef' if piece in ('if','return','else','new','var') else '#ffdc8a' if piece[0].isupper() else '#e8effe'
        text(d,x,352,piece,ft,tint,'mono','lm');x+=d.textlength(piece,font=font(ft,'mono'))
    if n<len(keys) or int(t*2.5)%2==0:d.rectangle((x+3,328,x+6,377),PAPER)
    text(d,217,440,'}',38,'#fbc45c','mono','lm')
    text(d,1160,664,'Ln '+str(num+2)+'   Col '+str(n+5),20,GRAY,'mono','rm')
    if t<.67:cursor(d,*track(730,438,284,348,t/.29),t,.29)
    if keys and t>keys[-1]+.08:
        cursor(d,*track(316,394,974,186,(t-keys[-1])/.44),t,span+.1)
def scene_view(d,plan,i,t,span):
    # Grab, hesitate, drag, overshoot, make one small corrective motion, release.
    b=plan['beats'][i];drop=beat_time(b,'yoink',span*.57);down=min(.64,drop*.38)
    z=clip((t-down)/max(.25,drop-down));v=.24*smooth(z/.37)+.81*smooth((z-.41)/.53)-.05*smooth((z-.94)/.06)
    d.rectangle((0,0,W,H),'#28292c')
    d.rectangle((0,0,W,46),'#3a3b3e')
    for j,c in enumerate([CORAL,HONEY,'#62d477']):oval(d,21+24*j,23,6,6,c)
    d.polygon([(573,10),(573,35),(594,22)],PAPER);d.rectangle((638,11,643,32),PAPER);d.rectangle((650,11,655,32),PAPER)
    d.line((699,11,699,32,719,22,699,11),PAPER,2);text(d,1114,23,'SCENE REPLAY',16,GRAY,'mono')
    for x,s in [(21,'Hierarchy'),(259,'Scene'),(373,'Game'),(1024,'Inspector')]:
        text(d,x,69,s,19,PAPER if x!=373 else GRAY,'normal','lm')
    d.rectangle((235,90,996,582),'#617aa0')
    d.rectangle((235,232,996,582),'#525e74')
    for j in range(-8,9):
        x=620+j*45;a=620+j*138
        d.line((x,232,a,582),'#66758b',2)
    for dist in (7,19,35,54,78,109,145,193,260,338):d.line((237,232+dist,994,232+dist),'#78879c',1)
    d.rectangle((0,90,233,579),'#2e2f33');d.rectangle((996,90,W,580),'#2e2f33')
    for j,s in enumerate(['-  Test room','    Camera','    Sun','    Blue','    Purple']+(['    Steve'] if plan['rescue'] else [])):
        y=123+j*38
        if j==3:box(d,0,y-17,231,35,0,'#3465a1')
        text(d,16,y,s,20,PAPER,'normal','lm')
    text(d,1022,131,'Blue',24,PAPER,'heavy','lm')
    text(d,1022,194,'Transform',21,PAPER,'heavy','lm')
    for j,(k,val) in enumerate([('X',-1.14-v*3.35),('Y',0),('Z',1.5)]):
        y=243+47*j
        text(d,1030,y,k,19,GRAY,'mono','lm')
        box(d,1063,y-17,192,35,4,'#1b1c20')
        text(d,1077,y,f'{val:.2f}',20,PAPER,'mono','lm')
    for j,s in enumerate(['Box Collider','Interaction','Animator']):text(d,1020,416+j*43,'›   '+s,20,'#b7bac3','normal','lm')
    x=527-199*v;y=439-7*sin(pi*z)
    oval(d,646,453,220,90,None,HONEY if v<.56 else VIOLET,5)
    if plan['rescue']:bot(d,658,464,61,t,.35,CORAL,roll=1.51)
    bot(d,857-64*smooth((t-drop-.1)/.52),440,71,t+.8,-.55,VIOLET)
    bot(d,x,y,72,t,.42,SKY)
    a=x+15;c=y-76
    d.line((a,c,a+83,c),'#ff4539',6);d.polygon([(a+76,c-10),(a+100,c),(a+76,c+10)],CORAL)
    d.line((a,c,a,c-97),'#97ef32',6);d.polygon([(a-10,c-88),(a,c-113),(a+10,c-88)],'#97ef32')
    if t>=drop+.16:
        scribble(d,[(703,191),(751,192),(793,212),(812,261)],HONEY,5)
        marker(d,640,170,b['label'].lower(),36)
    if t<down:p=track(129,237,601,363,t/down)
    elif t<=drop:p=(x+74,y-76)
    else:p=track(x+74,y-76,416,516,(t-drop-.06)/.46)
    cursor(d,*p,t,down if t<(down+drop)/2 else drop)
    d.rectangle((0,580,W,H),'#25262b');text(d,39,607,'Project       Console',18,GRAY,'normal','lm')
def rescue_take(img,d,plan,i,t,span,keys):
    b=plan['beats'][i];u=t/span
    if i==0 or (i==1 and t<beat_time(b,'great',span*.43)):
        street(d,plan,t)
        T=t if i==0 else t+3.05
        fall=beat_time(plan['beats'][0],'down',.42)
        roll=1.57*smooth((T-fall+.27)/.33)+.11*sin((T-fall)*18)*math.exp(-max(0,T-fall)*5) if T>fall-.27 else 0
        bot(d,651,488,103,T*.4,.04,CORAL,20*max(0,1-((T-.13)/.13)**2),roll=roll)
        zap(d,692,463,T-fall,128)
        if T<1.18:marker(d,656,141,'Steve',47,HONEY,4);scribble(d,[(640,184),(648,210),(640,258)])
        for side,col in [(-1,SKY),(1,VIOLET)]:
            start=.70 if side==-1 else 2.22
            x=644+side*(263+540*(1-smooth((T-start)/.65)))
            bot(d,x,446,92,T+side,-side*.65,col,abs(sin(T*9))*13 if T<start+.65 else 0)
            if T>start+.51:
                box(d,x-67,154,134,65,14,INK,PAPER,3)
                text(d,x,186,'HOLD',29,ACID if i==0 else HONEY,'mono')
        if i==1:
            if t>.30:marker(d,634,91,'wait.',59,HONEY,-4)
            return punch(img,1.27+.02*u,653,345)
        return punch(img,(1.39-.38*smooth((t-.78)/.33))+.09*math.exp(-((t-fall)/.08)**2),626,353)
    if i==1 or i==7:
        start=beat_time(b,'great',span*.43) if i==1 else 0
        waiting(d,t-start,u,i==7,plan)
        if i==7:
            if u>.33: return punch(img,1.48+.14*smooth((u-.63)/.1),883,355)
            return punch(img,1.76-0.76*smooth(u/.32),630,202)
        return punch(img,1.52-.52*smooth((t-start-.42)/.19),625,280)
    if i==2:
        split=beat_time(b,'for',span*.62)
        if t<split:
            sketch(d,plan,i,t,span,keys);return punch(img,1.03+.12*smooth((t-.6)/.86),522,332)
        street(d,plan,t)
        d.polygon([(390,333),(793,333),(951,546),(255,546)],'#405466',PAPER,6)
        bot(d,606,469,112,t,.33,SKY)
        d.line((966,221,966,514),'#262a3a',14);box(d,889,116,155,164,18,'#2063b0',PAPER,8)
        text(d,966,195,'P',119,PAPER)
        marker(d,263,204,'one guy.',47,HONEY,5);scribble(d,[(243,246),(316,287),(423,300)])
        return punch(img,1.07+.05*smooth((t-split)/.38))
    if i==3:
        scene_view(d,plan,i,t,span)
        at=beat_time(b,'yoink',span*.57)
        return punch(img,1+.22*smooth((t-at+.23)/.18)-.22*smooth((t-at-.49)/.21),559,359)
    if i==4 and t>span*.52:
        sketch(d,plan,i,t,span,keys)
        if u>.77:
            marker(d,864,222,'same frame?!',41,HONEY,5)
            scribble(d,[(842,259),(748,282),(665,320)])
        return punch(img,1.27,567,355)
    if i in (4,6):
        street(d,plan,t)
        impact=beat_time(b,'hit',.94)
        alive=smooth((t-beat_time(b,'pick',span*.7)+.18)/.26) if i==6 else 0.
        bot(d,647,513,108,t,.18,CORAL,64*sin(pi*alive),roll=1.55*(1-alive))
        bot(d,397,474,92,t+.32,.55,VIOLET)
        if t<impact:
            x=650+810*(1-smooth((t-impact+.45)/.45))
            for j in range(3):d.line((x+28,330+j*21,x+147+j*28,330+j*21),PAPER,5)
            oval(d,x,352,44,44,'#ffc13d',CORAL,9)
        zap(d,685,350,t-impact,204)
        if i==6:
            if t>impact:marker(d,389,129,'1. check hit',42,HONEY,3)
            if u>.53:marker(d,874,155,'2. rescue',44,ACID,-4)
            if alive>.92:zap(d,651,357,t-beat_time(b,'pick',span*.7)-.08,182)
        else:
            if t>impact-.07:marker(d,843,147,'at the same time.',42,HONEY,-5)
        return punch(img,1.06+.12*math.exp(-((t-impact)/.13)**2),661,360)
    if i==5:
        end=beat_time(b,'yours',span*.47)+.41
        if t<end:
            street(d,plan,t)
            bot(d,620,525,164,t,.28*sin(t*3.4),CORAL,30*abs(sin(t*5)))
            marker(d,945,163,'totally fine',44,HONEY,-9)
            return punch(img,1+.075*t)
        memorial(d,t-end)
        return punch(img,1.04+.028*(t-end),640,330)
    return img

def phrases(b,span):
    words=b['voice'].split()
    times=[v for _,v in b.get('spoken',[])] or [span*n/len(words) for n in range(len(words))]
    groups=[];start=0
    for i,w in enumerate(words):
        if i==len(words)-1 or w.endswith(('.','!','?','…')) or (w.endswith(',') and i-start>0) or (i-start>=3 and len(words)-i!=2 and (i-start>=5 or w.lower() not in ('a','the','in','at','i','to','on','an','of','if','same','still','pick'))) or times[i+1]-times[i]>.70:
            end=min(times[i+1] if i+1<len(words) else span,times[i]+max(.45,len(w)*.064)+.12)
            if i==len(words)-1:end=max(end,min(span,b.get('out',end)+.07))
            groups.append((times[start],end,' '.join(words[start:i+1])))
            start=i+1
    return groups
def frame(plan,i,t,span,keys,captions=True):
    b=plan['beats'][i];kind=b['kind'];u=t/span
    img=Image.new('RGB',(W,H),INK);d=ImageDraw.Draw(img)
    if kind=='footage':
        img=show_media(img,plan,b,t,span)
    elif 'target' in plan and kind not in ('code','unity','cold','gag','end','compare'):
        img=illustration(img,b,t,u)
    elif plan.get('rescue'):
        img=rescue_take(img,d,plan,i,t,span,keys)
    elif kind=='code':
        sketch(d,plan,i,t,span,keys)
        img=punch(img,1.04+.1*smooth((u-.31)/.4),552,350)
    elif kind=='unity':
        scene_view(d,plan,i,t,span)
        img=punch(img,1+.11*smooth((u-.54)/.16),617,350)
    else:
        img=other_take(plan,i,t,span,keys)
    d=ImageDraw.Draw(img)
    if (i==0 and t<1.8) or kind in ('code','unity'):
        text(d,32,676,'MAGS  /  RENDERED REPLAY',15,'#ddddea','mono','lm',stroke=2)
    if i and 'target' in plan and t<.17 and i%4==0:
        edge=round(1440*smooth(t/.17))
        d.polygon([(edge-154,0),(edge+28,0),(edge-60,H),(edge-242,H)],HONEY)
    if i==len(plan['beats'])-1:
        text(d,1244,679,plan['tag']+'   '+(str(plan['done'])+' / '+str(plan['total'])+' TASKS' if plan['total'] else 'PLANNING'),17,PAPER,'mono','rm',stroke=2)
    # Give the voice space between clauses. Subtitles stay fixed when the picture cuts.
    if not captions:return img
    for start,end,s in phrases(b,span):
        if not start<=t<end:continue
        accent=(len(s.split())<=2 or s.endswith(('?','!'))) and len(s)<24
        f=round(58+4*math.exp(-max(0,t-start)*15)) if accent else 53
        text(d,642,619,s,f,INK,'heavy',stroke=7,limit=1126)
        text(d,640,614,s,f,HONEY if accent else PAPER,'heavy',stroke=5,limit=1126)
    return img
def other_take(plan,i,t,span,keys):
    b=plan['beats'][i];kind=b['kind'];u=t/span
    img=Image.new('RGB',(W,H),INK);d=ImageDraw.Draw(img)
    seed=plan['seed'];accent=[HONEY,ACID,SKY,VIOLET][seed%4]
    hero=[CORAL,VIOLET,SKY][seed%3]
    street(d,plan,t)
    if kind=='cold':
        x=301-500*(1-smooth(t/.42))
        bot(d,x,516,141,t,.39+.11*sin(t*5),hero,80*max(0,1-((t-.28)/.24)**2))
        box(d,522,153,652,302,21,INK,PAPER,5)
        text(d,564,208,plan['tag']+'   /   DEV DIARY',23,accent,'mono','lm')
        words=plan['subject'].split()
        half=min(range(1,len(words)),key=lambda j:abs(len(' '.join(words[:j]))-len(' '.join(words[j:]))),default=len(words))
        for j,line in enumerate([' '.join(words[:half]),' '.join(words[half:])]):
            text(d,564,292+j*79,line,62,PAPER,'heavy','lm',limit=580)
        if u>.51:scribble(d,[(611,478),(554,514),(478,506),(423,479)],HONEY)
        return punch(img,1+.048*smooth((u-.3)/.12))
    if kind in ('gag','end'):
        closing=kind=='end'
        if plan['prop']=='queue':
            waiting(d,t,u,closing,plan)
            return punch(img,1+.21*smooth((u-.5)/.09),790,345)
        if plan['prop']=='tower':
            bot(d,277,488,117,t,.58,hero)
            count=7 if closing else 5
            for j in range(count):
                wait=.05+j*.11
                a=max(0,t-wait)
                drop=580*(1-clip(a/.27))**2
                topple=smooth((u-.54-.019*j)/.25) if closing or j>1 else 0
                x=782+(j+1)*7*sin(4*t)+topple*(j-1)*55
                y=510-74*j-drop+topple*max(0,j-1)*72
                box(d,x-111,y-64,222,70,8,[SKY,HONEY,CORAL,VIOLET][j%4],INK,5)
                text(d,x,y-30,'0'+str(j+1),32,INK,'mono')
            if u>.64:marker(d,336,124,'...oops',63,HONEY,7)
            return punch(img,1+.077*smooth((u-.61)/.12),723,364)
        down=smooth((u-.3)/.07)-smooth((u-.44)/.06)
        for j in range(3 if closing else 1):
            x=785+(j-1)*325 if closing else 771
            w=138 if closing else 270
            box(d,x-w,389,2*w,119,24,'#353347',INK,6)
            oval(d,x,395,w,63,'#777a96',INK,5)
            box(d,x-w*.81,290+70*down,1.62*w,109-70*down,13,'#ab2637')
            oval(d,x,293+70*down,w*.81,52,CORAL,INK,5)
            oval(d,x-37,278+70*down,w*.45,13,'#ff947a')
            if j==0:cursor(d,*track(1133,143,x,292+70*down,u/.32),t,span*.32)
        bot(d,215 if not closing else 127,480,92,t,.45,hero,120*sin(clip((u-.35)*2.3)*pi))
        marker(d,664,132,b['label'].lower(),49,HONEY,5)
        return punch(img,1+.135*down,682,349)
    if kind=='compare':
        for j,word in enumerate(['THE PLAN','THE REALITY']):
            x=313+j*650
            box(d,x-260,80,520,474,22,INK,'#8b94a8',4)
            text(d,x,139,word,31,accent if j==0 else PAPER,'mono')
            bot(d,x,468,96,t,.28 if not j else -.24,hero,31*abs(sin(4*t)) if not j else 0,
                roll=1.45*smooth((u-.34)/.12) if j else 0)
        if u>.5:marker(d,1057,235,'huh.',47,HONEY)
        return punch(img,1+.16*smooth((u-.69)/.13),849,365)
    # Work log closeups use saved facts. No simulated console pass or synthetic build log.
    if kind=='notes':
        d.rectangle((0,0,W,H),'#23403f')
        for x in range(0,W,34):d.line((x,0,x,H),'#315654')
        for y in range(0,H,34):d.line((0,y,W,y),'#315654')
        box(d,118,81,1031,450,8,'#19252d');box(d,102,66,1031,450,8,'#fff4ce')
        for x in range(151,1130,73):oval(d,x,89,10,10,'#23403f')
        for y in range(204,502,65):d.line((125,y,1113,y),'#b7cfc9',2)
        text(d,157,160,'DEV NOTES    /    '+plan['tag'],25,'#537977','mono','lm')
        history=plan['history']
        n=sum(x['kind']=='notes' for x in plan['beats'][:i])
        point=history[min(n,len(history)-1)] if history else {}
        title=point.get('title') or plan['subject']
        detail=point.get('result') or ' · '.join(point.get('stages',[])) or plan['goal']
        text(d,158,246,title,41,INK,'heavy','lm',limit=934)
        text(d,158,310,point.get('status',plan['gate'].upper() or 'PLANNING'),26,'#b02e3c','mono','lm')
        import textwrap
        for j,line in enumerate(textwrap.wrap(detail,44)[:2]):text(d,158,376+63*j,line,32,INK,'normal','lm',limit=919)
        d.line((160,277,160+min(885,int(font(40).getlength(title)))*smooth((u-.22)/.39),271),CORAL,5)
        return punch(img,1+.08*u)
    ui(d,126,85,1028,463);text(d,640,121,'WORK LOG   /   '+plan['tag'],22,GRAY,'mono')
    for j,step in enumerate(plan['history']):
        y=189+j*69;z=smooth((t-.17*j)/.21)
        box(d,173,y-26,922,56,7,'#293046')
        text(d,197,y,step['status'] if z>.5 else '···',20,ACID if plan['checklist'][j][1] else HONEY,'mono','lm',limit=147)
        text(d,365+35*(1-z),y,step['title'],28,PAPER,'normal','lm',limit=703)
    if not plan['history']:
        text(d,640,272,plan['subject'],48,HONEY,limit=862)
        text(d,640,371,'Planning · no tasks yet',32,PAPER,'normal')
    cursor(d,*track(884,154,332,216+68*max(0,len(plan['history'])-1),u*1.6),t,span*.59)
    return punch(img,1+.055*u)
def stamp(t):
    ms=round(t*1000);return f'{ms//3600000:02}:{ms//60000%60:02}:{ms//1000%60:02},{ms%1000:03}'
def save(path,data):
    tmp=path.with_name('.new-'+uuid.uuid4().hex)
    with tmp.open('xb') as f:f.write(data)
    tmp.replace(path)
def render(plan,out,mode,key=None,narrator='auto',progress=lambda n:None):
    if mode!='narrate' or not key:raise ValueError('confirmed ElevenLabs v4 narration required')
    voice=delivery(plan,narrator)
    batches(plan)
    out.mkdir(parents=True,exist_ok=True)
    if shutil.disk_usage(out).free < (200+plan.get('target',0))*2**20:raise OSError('storage')
    if plan.get('target'):choose_media(plan,out)
    shape=json.dumps(plan,ensure_ascii=False,indent=2).encode()
    save(out/'storyboard.json',shape)
    plan['_folder']=str(out)
    save(out/'performance.txt',('\n\n'.join(map(performance,plan['beats']))+'\n').encode())
    save(out/'script.txt',('\n\n'.join(b['voice'] for b in plan['beats'])+'\n').encode())
    with tempfile.TemporaryDirectory(dir=out) as td:
        work=Path(td)
        if plan.get('target'):
            data,times,source=timed_audio(plan,work,mode,key,voice)
        else:
            data,times,source=eleven(plan,work,key,voice)
            save(out/'narration.mp3',(work/'voice.mp3').read_bytes())
        if source!=SOURCE:raise ValueError('v4 narration missing')
        if times[-1]>max(120,plan.get('target',0)+.01):raise ValueError('duration')
        fps=24 if plan.get("target") else 30; events=[];captions=[];edits=[]
        for i,b in enumerate(plan['beats']):
            a,z=times[i:i+2];span=z-a
            if plan['rescue']:
                if i==0:events.extend([(a+.43,'fall',0),(a+1.27,'tap',520),(a+2.76,'tap',566)])
                if i==1:
                    bell=beat_time(b,'great',span*.43)
                    events.extend([(a+.96,'silence',a+bell+.23),(a+bell+.07,'bell',958),(a+bell+.22,'bell',723)])
                if i==3:events.extend([(a+beat_time(b,'yoink',span*.57)-.17,'whip',440),(a+beat_time(b,'purple',span*.78),'bell',742)])
                if i in (4,6):events.append((a+beat_time(b,'hit',.95),'fall',0))
                if i==5:
                    cut=a+beat_time(b,'yours',span*.47)+.41
                    events.extend([(cut-.49,'silence',z+.07),(cut+.13,'piano',164.81),(cut+.17,'piano',196),(cut+.2,'piano',246.94)])
                if i==6:events.append((a+beat_time(b,'pick',span*.7),'boing',0))
                if i==7:events.extend([(a+.02,'bell',958),(a+.2,'bell',723),(a+.98,'silence',z)])
            else:
                if i in (2,6):events.append((a,'snap',0))
                if i==3:events.append((a+.01,'zip',0))
                if b['kind']=='gag':events.extend([(a-.19,'silence',a+.35),(a+.32,'boing',0)])
            if b['kind']=='unity':
                drop=beat_time(b,'yoink',span*.57)
                events.extend([(a+min(.64,drop*.38),'tap',980),(a+drop,'tap',690)])
            keys=[]
            if b['kind']=='code':
                off=span*.52 if plan['rescue'] and i==4 else 0
                stop=beat_time(b,'for',span*.62) if plan['rescue'] and i==2 else span
                keys=[off+j for j in reveal(plan['lines'][plan['beats'][i].get('line',0)],stop-off,plan['seed']+i)]
                events+= [(a+x,'tap',680+(n*117)%430) for n,x in enumerate(keys)]
            for left,right,part in phrases(b,span):
                captions.append(f'{len(captions)+1}\n{stamp(a+left)} --> {stamp(a+right)}\n{part}\n')
            edits.append(dict(shot=i+1,kind=b['kind'],start=a,end=z,keystrokes=keys,
                              dialogue=b['voice'],delivery=b['delivery'],label=b['label'],words=b.get('spoken',[]),media=b.get('media'),task=b.get('task')))
        save(out/'captions.srt','\n'.join(captions).encode())
        save(out/'timeline.json',json.dumps(dict(fps=fps,audio=source,narration=plan['narration'],clips=edits),indent=2).encode())
        if plan.get('target'):
            save(out/'chapters.json',json.dumps([dict(c,start=times[c['shot']-1]) for c in plan['chapters']],indent=2).encode())
            (out/'assets').mkdir(exist_ok=True)
        mix(data,events,times[-1],work/'mix.wav')
        del data
        # Keep the timeline as independently editable ranges in a single, fast-start H.264 master.
        cmd=[FF,'-v','error','-filter_threads','1','-threads','1','-thread_queue_size','2','-f','rawvideo','-vcodec','rawvideo','-pix_fmt','rgb24','-s','1280x720','-r',str(fps),'-i','pipe:0',
             '-i',str(work/'mix.wav'),'-c:v','libx264','-preset','veryfast','-tune','zerolatency','-threads','2','-crf','21','-maxrate','2100k','-bufsize','3400k','-pix_fmt','yuv420p',
             '-g','60','-force_key_frames',','.join(str(t) for t in times[:-1]),'-c:a','aac','-b:a','128k','-movflags','+faststart',str(work/'cut.mp4')]
        child=subprocess.Popen(cmd,stdin=subprocess.PIPE,stderr=subprocess.DEVNULL)
        try:
            for i,edit in enumerate(edits):
                a,z=edit['start'],edit['end']
                progress(i+1)
                for n in range(math.ceil(a*fps),math.ceil(z*fps)):
                    im=frame(plan,i,n/fps-a,z-a,edit['keystrokes'])
                    if plan.get('target') and n==math.ceil((a+(z-a)*.58)*fps):
                        art=frame(plan,i,(z-a)*.58,z-a,edit['keystrokes'],False)
                        art.save(out/'assets'/f"{i+1:03d}-{edit['kind']}.png")
                    child.stdin.write(im.tobytes())
            child.stdin.close()
            if child.wait(timeout=45)!=0:raise OSError('encode')
        finally:
            if child.poll() is None:child.kill();child.wait()
        film=work/'cut.mp4'
        if film.stat().st_size>268435456:raise ValueError('movie too large')
        run([FF,'-v','error','-xerror','-threads','2','-i',str(film),'-map','0:v','-map','0:a','-threads','1','-f','null','-'],timeout=900)
        # Split at the actual forced key frames without transcoding or wasting generation credits.
        shots=out/'shots';shots.mkdir(exist_ok=True)
        run([FF,'-v','error','-y','-i',str(film),'-c','copy','-f','segment','-segment_times',','.join(str(x) for x in times[1:-1]),'-segment_time_delta','0.022','-reset_timestamps','1',str(shots/'take-%02d.mp4')])
        digest=hashlib.sha256()
        with film.open('rb') as stream:
            while block:=stream.read(1048576):digest.update(block)
        size=film.stat().st_size;film.replace(out/'cut.mp4')
        return dict(bytes=size,hash=digest.hexdigest(),duration=round(times[-1],2),voice=source,mediaShots=plan.get('mediaShots',0))

def main():
    os.umask(0o077)
    req=json.loads(sys.stdin.buffer.read(1_048_577))
    if os.getenv('MAGS_CLOUD_CUT')=='1':
        if req['mode']=='narrate':req['apiKey']=Path('/run/mags-provider-key').read_text().strip()
        else:req.pop('apiKey',None)
        req.pop('voice',None)
        req.pop('dialogue',None)
        req.pop('draft',None)
    if not re.fullmatch('[a-f0-9]{64}',req['id']) or not word(req['idea']):raise ValueError('job')
    out=Path.home()/'.mags-private'/'devlogs'/req['id']
    if out.resolve()!=out or not out.is_dir():raise ValueError('directory')
    plan=director(req) if req.get("length") else story(req)
    result=render(plan,out,req['mode'],req.get('apiKey'),req.get('narrator','auto'))
    print(json.dumps(result),flush=True)
if __name__=='__main__':main()
