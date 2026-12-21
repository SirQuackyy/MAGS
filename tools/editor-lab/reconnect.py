"""Reconnect the preview without changing Play state, selection, or real projects."""
from probe import call
from pathlib import Path
import argparse, socket, struct, subprocess, time, uuid
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("project", type=Path)
parser.add_argument("--sizes", action="store_true", help="alternate 720p, 540p and unknown requests")
parser.add_argument("--cycles", type=int, default=50, choices=range(1, 101), metavar="1-100")
opts = parser.parse_args()
p = opts.project.resolve(strict=True)
if not (p / ".mags-disposable").is_file():
    raise ValueError("expected the marked editor lab")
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

for i in range(opts.cycles):
    owner = uuid.uuid4().hex
    address = Path('/tmp/mags-'+owner)
    address.mkdir(mode=0o700)
    args = {'owner':owner, 'editorEpoch':epoch}
    # Each of the three sizes sees both graceful and abrupt closure. An
    # unsupported request must never expand the buffer or resize the next peer.
    requested = (None, "960x540", "16384x16384")[i % 3] if opts.sizes else None
    if requested:
        args["previewSize"] = requested
    expected = (960, 540) if requested == "960x540" else (1280, 720)
    try:
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(address/'frames'))
            listener.listen(1)
            listener.settimeout(6)
            connection = call(p,'viewport_open',args)
            assert connection['wire']==2 and connection['format']=='BGRA8'
            assert (connection['width'], connection['height']) == expected
            client,_ = listener.accept()
            with client, client.makefile('rb') as stream:
                client.settimeout(6)
                assert stream.read(32)==owner.encode('ascii')
                if i==0:
                    assert not call(p,'viewport_close',dict(args,owner=uuid.uuid4().hex))['closed']
                seq, stamp, drops, width, height, size, kind = struct.unpack('<7Q',stream.read(56))
                assert (width, height) == expected and size == width * height * 4 and kind == 0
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
    print('connection',i+1, f'{width}x{height}', 'first sequence',seq,'RSS KiB',int(rss),flush=True)
assert call(p,'ping',{})['epoch']==epoch
after = call(p,'editor_objects',{'action':'status','editorEpoch':epoch})
assert after['dirty']==state['dirty'] and after['playing']==state['playing'] and after['selection']==state['selection']
print(opts.cycles, 'reconnects, stable session, selection and dirty state')
