"""Install the isolated renderer for the current desktop user, never system Python."""
from pathlib import Path
import subprocess as sp, sys, venv
dest=Path.home()/'.local/share/mags-private/devlog/venv'
if sys.version_info<(3,10):raise SystemExit('Python 3.10 or newer required')
venv.EnvBuilder(with_pip=True).create(dest)
py=dest/('Scripts/python.exe' if sys.platform=='win32' else 'bin/python')
sp.run([py,'-m','pip','install','--disable-pip-version-check','--no-cache-dir','--only-binary=:all:','Pillow==12.3.0','imageio-ffmpeg==0.6.0'],check=True)
sp.run([py,'-I','-c','from PIL import Image;import imageio_ffmpeg as f;print("FFmpeg",f.get_ffmpeg_version())'],check=True)
