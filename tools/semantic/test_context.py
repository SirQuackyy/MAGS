"""End-to-end Roslyn process tests using immutable, generated compiler manifests."""
import json
import subprocess
import sys
from pathlib import Path

def main(helper):
    file="Assets/Player.cs"
    code="\n".join(["#if A || B || C || D || E","class Player {int Hud;int Tick(){return Hud;}}","#endif"])
    # Expose the reference without a declaration token on the same line.
    code=code.replace("Hud;int Tick()","Hud;\nint Tick()")
    query={"Sources":{file:code},"Assemblies":{file:"Game"},"References":{"Game":[]},
        "Findings":[{"File":file,"Line":3,"Symbol":"Hud"}],"Detailed":True}
    def run():
        r=subprocess.run(["dotnet",str(helper)],input=json.dumps(query),capture_output=True,text=True,check=True)
        return json.loads(r.stdout)
    unknown={"Verified":[],"Inconclusive":[0]}
    assert run()==unknown
    unit={"Name":"Game","Sources":[file],"Defines":["B"],"Compiled":[],"References":[]}
    query["Context"]={"Version":1,"Target":"StandaloneOSX","Editor":"6000.5","Assets":[{"Path":file,"Hash":"a"*32}],
        "EditorAssemblies":[dict(unit,Defines=["UNITY_EDITOR","E"])],"PlayerAssemblies":[unit]}
    assert run()=={"Verified":[0],"Inconclusive":[]}
    query["Context"]["PlayerAssemblies"]=[]
    assert run()==unknown
    query["Context"]["PlayerAssemblies"]=[unit]
    query["Context"]["Assets"][0]["Hash"]="0"*32
    assert run()==unknown
    query["Context"]["Assets"][0]["Hash"]="a"*32
    query["Sources"][file]=code.replace("int Hud;","int Different;")
    assert run()["Verified"]==[]
    del query["Detailed"],query["Context"]
    assert run()==[]
    print("Roslyn compiler context tests passed (6 cases)")

if __name__=="__main__":
    main(Path(sys.argv[1]))
