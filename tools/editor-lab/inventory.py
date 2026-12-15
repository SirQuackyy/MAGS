"""Compare approved destinations and inventory the compiled role-scoped MCP server."""
import csv, json, pathlib, re, subprocess, sys, tempfile, os, hashlib

binary, reference, output = map(pathlib.Path,sys.argv[1:])
with reference.open(encoding="utf-8-sig") as f:
    expected = [(r['Tab variant'],r['Existing ID']) for r in csv.DictReader(f)]
panels = re.findall(r'^    (\w+) => \("([^"]+)"',pathlib.Path('crates/gamedev-studio/src/app/nav.rs').read_text(),re.M)
assert len(panels)==66 and sorted(expected)==sorted(panels), set(expected)^set(panels)
roles = pathlib.Path('crates/studio-core/src/roles.rs').read_text().split('pub fn dir(self)')[1].split('pub fn display_name')[0]
names = re.findall(r'Role::\w+ => "([^"]+)"',roles)
assert len(set(names))==8
inventory = {}
with tempfile.TemporaryDirectory() as d:
    env = dict(HOME=d, PATH=os.environ['PATH'],USERPROFILE=d,APPDATA=d,XDG_CONFIG_HOME=d)
    for role in names:
        cmd = [binary.resolve(),'--project',d,'--role',role]
        request = json.dumps(dict(jsonrpc='2.0',id=1,method='tools/list',params={}))+'\n'
        with subprocess.Popen(cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,env=env) as p:
            p.stdin.write(request)
            p.stdin.flush()
            tools = json.loads(p.stdout.readline())['result']['tools']
            p.stdin.close()
            p.wait(timeout=8)
        for t in tools:
            digest = hashlib.sha256(json.dumps(t['inputSchema'],sort_keys=True).encode()).hexdigest()
            inventory.setdefault(t['name'],{})[role]=digest
        print(role, len(tools))
print('destinations',len(panels),'unique tools',len(inventory))
output.write_text(json.dumps(dict(panels=dict(panels), tools=inventory),sort_keys=True,indent=2)+'\n')
