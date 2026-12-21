"""Compare approved destinations and inventory the compiled role-scoped MCP server."""
import csv, json, pathlib, re, subprocess, sys, tempfile, os, hashlib

binary, reference, output = map(pathlib.Path,sys.argv[1:4])
# Optional compact, read-only catalogue for the desktop. No tool execution.
if not 4 <= len(sys.argv) <= 6:
    raise SystemExit("expected MCP PANEL_MAP INVENTORY [INPUTS [FORMS]]")
catalog = pathlib.Path(sys.argv[4]) if len(sys.argv) >= 5 else None
forms = pathlib.Path(sys.argv[5]) if len(sys.argv) == 6 else None
contracts = {}
fields = {}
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
            schema = t['inputSchema']
            if forms:
                if contracts.setdefault(t['name'], schema) != schema:
                    raise ValueError(f"Role-dependent schema requires a separate form for {t['name']}")
            required = sorted(schema.get('required',[]))
            optional = sorted(set(schema.get('properties',{})) - set(required))
            fields.setdefault(t['name'],{})[role] = (required, optional)
        print(role, len(tools))
print('destinations',len(panels),'unique tools',len(inventory))
output.write_text(json.dumps(dict(panels=dict(panels), tools=inventory),sort_keys=True,indent=2)+'\n')

if catalog:
    rows = ['tool\troles\trequired\toptional']
    for tool, grants in sorted(fields.items()):
        # A new role-specific input contract needs a separate view, not a
        # misleading union of fields that can't be sent to any one role.
        required, optional = next(iter(grants.values()))
        assert all(pair == (required, optional) for pair in grants.values()), tool
        assert all(not any(c.isspace() for c in key) for key in [tool,*grants,*required,*optional])
        rows.append('\t'.join([tool,' '.join(sorted(grants)),
                               ' '.join(required) or '-', ' '.join(optional) or '-']))
    catalog.write_text('\n'.join(rows)+'\n')

if forms:
    # One tool per line. Keep role grants in the existing input inventory.
    rows = [json.dumps(tool) + ":" + json.dumps(schema, sort_keys=True, separators=(",", ":"))
            for tool, schema in sorted(contracts.items())]
    forms.write_text("{\n" + ",\n".join(rows) + "\n}\n", encoding="utf-8")
