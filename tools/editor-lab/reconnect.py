"""Reconnect the preview without changing Play state, selection, or real projects."""
from probe import call
from pathlib import Path
import socket, struct, subprocess, sys, time, uuid
p = Path(sys.argv[1])
ping = call(p, 'ping', {})
epoch = ping['epoch']
state = call(p, 'editor_objects', {'action':'status','editorEpoch':epoch})
assert not state['playing'] and not state['dirty'] and state['activeScene']=='Assets/North Pier.unity'
try:
    call(p, 'editor_objects', {'action':'snapshot','editorEpoch':uuid.uuid4().hex})
except RuntimeError as error:
    print("rejected stale session", str(error)[:80])
else:
    raise AssertionError("An old session must not work")

for i in range(50):
    owner = uuid.uuid4().hex
    address = Path('/tmp/mags-'+owner)
    address.mkdir(mode=0o700)
    args = {'owner':owner, 'editorEpoch':epoch}
    try:
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(address/'frames'))
            listener.listen(1)
            listener.settimeout(6)
            connection = call(p,'viewport_open',args)
            assert connection['wire']==2 and connection['format']=='BGRA8'
            client,_ = listener.accept()
            with client, client.makefile('rb') as stream:
                client.settimeout(6)
                assert stream.read(32)==owner.encode('ascii')
                if i==0:
                    assert not call(p,'viewport_close',dict(args,owner=uuid.uuid4().hex))['closed']
                seq, stamp, drops, width, height, size, kind = struct.unpack('<7Q',stream.read(56))
                assert (width,height,size,kind)==(1280,720,3686400,0)
                assert len(stream.read(size))==size
                if i%2==0:
                    assert call(p,'viewport_close',args)['closed']
        # Alternate graceful and abrupt disconnect. Verify Unity releases
        # the old endpoint independently before starting another session.
        time.sleep(.45 if i%2 else .1)
    finally:
        (address/'frames').unlink(missing_ok=True)
        address.rmdir()
    rss = subprocess.check_output(['ps','-o','rss=','-p',str(ping['pid'])])
    print('connection',i+1,'first sequence',seq,'RSS KiB',int(rss),flush=True)
assert call(p,'ping',{})['epoch']==epoch
after = call(p,'editor_objects',{'action':'status','editorEpoch':epoch})
assert after['dirty']==state['dirty'] and after['playing']==state['playing'] and after['selection']==state['selection']
print('50 reconnects, stable session, selection and dirty state')
