"""Create an empty, marked Unity fixture. Never reuse an existing directory."""
import argparse
from pathlib import Path
import shutil

parser = argparse.ArgumentParser()
parser.add_argument("directory", type=Path)
args = parser.parse_args()
here = Path(__file__).resolve().parent
bridge = here.parents[1] / 'crates/studio-templates/bundle/Packages/com.studio.agentbridge'
project = args.directory.expanduser().resolve()
if project.name != 'Lab' or not project.parent.is_dir():
    parser.error('Use a new Lab directory in an existing, isolated parent')
if not (bridge / 'package.json').is_file() or bridge.is_symlink():
    parser.error('The bundled AgentBridge package is unavailable')
for parent in project.parents:
    if (parent / 'ProjectSettings/ProjectVersion.txt').exists() or (parent / '.git').exists():
        parser.error('Choose a location outside an existing game or checkout')
project.mkdir(mode=0o700, exist_ok=False)
(project / '.mags-disposable').touch()
for folder in ('Assets', 'Packages', 'ProjectSettings'):
    (project / folder).mkdir()
(project / 'ProjectSettings/ProjectVersion.txt').write_text(
    'm_EditorVersion: 6000.5.10f1\nm_EditorVersionWithRevision: 6000.5.10f1 (3bd4f66ad299)\n')
shutil.copyfile(here / 'manifest.json', project / 'Packages/manifest.json')
shutil.copytree(bridge, project / 'Packages/com.studio.agentbridge')
for folder in ('Editor', 'Tests', 'PlayMode'):
    shutil.copytree(here / folder, project / 'Assets' / folder)
shutil.copyfile(here / 'PierWalk.cs', project / 'Assets/PierWalk.cs')
print('Created isolated fixture. The Editor has not been launched.')
