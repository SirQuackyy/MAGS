"""Verify a lost preview cannot leave a pending drag or a renderer behind."""
import argparse
from pathlib import Path
import socket
import struct
import time
import uuid

from probe import call


def require(value, reason):
    if not value:
        raise RuntimeError(reason)


def main(root):
    ping = call(root, 'ping', {})
    epoch = ping['epoch']

    def objects(action, **args):
        return call(root, 'editor_objects', dict(editorEpoch=epoch, action=action, **args))

    initial = objects('snapshot')
    require(initial['activeScene'] == 'Assets/North Pier.unity' and not initial['playing']
            and not initial['dirty'] and len(initial['rows']) == 47
            and initial['rows'][3]['name'] == 'Pier Lantern', 'wrong or dirty lab')
    selected = initial['rows'][3]['id']
    if (initial.get('selection') or {}).get('id') != selected:
        objects('select', id=selected, revision=initial['revision'])
    base = objects('status')
    require(base['selection']['id'] == selected, 'wrong lantern')
    owner = uuid.uuid4().hex
    session = dict(owner=owner, editorEpoch=epoch)
    path = Path('/tmp/mags-' + owner)
    path.mkdir(mode=0o700)
    opened = False
    token = None
    common = dict(id=selected, revision=base['revision'])
    try:
        with socket.socket(socket.AF_UNIX) as listener:
            listener.settimeout(6)
            listener.bind(str(path / 'frames'))
            listener.listen(1)
            hello = call(root, 'viewport_open', dict(session, cameraNavigation=1, selectionAxes=1))
            opened = True
            require(hello['wire'] == 3 and hello['selectionAxes'] == hello['transformPreview'] == 1,
                    'live preview unavailable')
            client, _ = listener.accept()
            with client, client.makefile('rb') as stream:
                client.settimeout(4)
                require(stream.read(32) == owner.encode(), 'wrong camera peer')
                token = objects('begin', owner=owner, **common)['gesture']
                stamp = time.time_ns() // 1000000
                client.sendall(struct.pack('<B32sQQBBf', 17, token.encode(), base['revision'],
                                           stamp, 1, 0, base['selection']['position'][0]+1.5))
                visible = False
                for _ in range(32):
                    header = stream.read(140)
                    require(len(header) == 140 and struct.unpack_from('<Q', header, 40)[0] == 3686400,
                            'bad frame')
                    require(len(stream.read(3686400)) == 3686400, 'incomplete image')
                    if struct.unpack_from('<Q', header, 56)[0] == stamp:
                        visible = True
                        break
                require(visible, 'no acknowledged proposed image')
                state = objects('status')
                require(state['selection'] == base['selection'] and not state['dirty'],
                        'preview wrote the real transform')
                # Drop the socket without cancelling the held gesture.
                client.shutdown(socket.SHUT_RDWR)
        time.sleep(1)
        require(call(root, 'viewport_close', session)['closed'], 'lost preview not closed')
        opened = False
        fresh = objects('begin', owner=uuid.uuid4().hex, **common)
        require(fresh['gesture'] != token, 'gesture token reused')
        token = fresh['gesture']
        objects('cancel', gesture=token, **common)
        token = None
        after = objects('snapshot')
        require(after['selection'] == base['selection'] and not after['dirty']
                and initial['rows'] == after['rows'], 'selection, hierarchy or dirty state changed')
        print('Fresh begin accepted after disconnect. Preview, selection, hierarchy and dirty checks passed.')
    finally:
        if token is not None:
            objects('cancel', gesture=token, **common)
        if opened:
            call(root, 'viewport_close', session)
        (path/'frames').unlink(missing_ok=True)
        path.rmdir()


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('project', type=Path)
    main(p.parse_args().project.resolve(strict=True))
