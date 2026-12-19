#if (DEBUG && targetEnvironment(simulator)) || WORKSPACE_FIXTURES
import Foundation

/// Reproducible, offline fixtures for screenshots and interaction tests.
/// No account credentials, production reads, or live control requests.
enum SimulatorStudy {
    static let enabled=ProcessInfo.processInfo.arguments.contains("--check-workspace")
    static let checkRunActions=ProcessInfo.processInfo.arguments.contains("--check-run-actions")
    static let owner="5d6f2c91-1883-4ab5-97c7-69f799843050"
    static let phone="5d6f2c91-1883-4ab5-97c7-69f799843051"
    static let mac="18c9dfaf-1883-4ab5-97c7-69f799843041"
    static let session="2d6f2c91-1883-4ab5-97c7-69f799843044"
    static let brief="Make dropped modules easier to spot in a crowded fight."
    static let planNames=["Define visibility rules","Build the marker","Connect pickup states","Test in co-op"]
    static let taskNames=["Pickup rules","Resolve pickup","Show owner","Co-op playtest"]
    static let planRoles=["Gameplay","VFX","UI","QA"]
    static let events:[[String:Any]] = [
        ["seq":1,"stamp":time-145000,"task":"ui","kind":"agent-message","key":"first","role":"UI agent","title":"Progress","text":"I added an owner label above each dropped module."],
        ["seq":2,"stamp":time-118000,"task":"ui","kind":"file-change","key":"second","role":"UI agent","title":"PickupLabel.cs","text":""],
        ["seq":3,"stamp":time-98000,"task":"ui","kind":"phone-message","key":"third","role":"UI agent","title":"You","text":"Can we tell owners apart without relying on color?"],
        ["seq":4,"stamp":time-95000,"task":"ui","kind":"agent-message","key":"fourth","role":"UI agent","title":"Update","text":"I’ll add the player number beside the name and check it in co-op."]]
    static let time=Int64(Date().timeIntervalSince1970*1000)
    static let ids=["rules","resolve","ui","play"]
    static let dependencies=[[],["rules"],["rules"],["resolve","ui"]]
    static let model:Data={
        // A low-poly, asymmetric field radio, used to exercise actual mesh loading.
        var output="o radio\n",index=1
        func box(_ x:Double,_ y:Double,_ z:Double,_ w:Double,_ h:Double,_ d:Double,_ color:String){
            for k in 0..<8 {
                let vx=x+(k&1==0 ? -w:w)/2
                let vy=y+(k&2==0 ? -h:h)/2
                let vz=z+(k&4==0 ? -d:d)/2
                output+="v \(vx) \(vy) \(vz) \(color)\n"
            }
            for face in [[0,2,3,1],[4,5,7,6],[0,4,6,2],[1,3,7,5],[0,1,5,4],[2,6,7,3]] {
                output+="f "+face.map{String($0+index)}.joined(separator:" ")+"\n"
            }
            index+=8
        }
        let ink="0.16 0.17 0.19",gold="0.96 0.59 0.09"
        box(0,0,0,3.5,1.9,1.15,gold)
        for x in [-1.6,1.6] {box(x,0,0,0.25,2.0,1.26,ink)}
        box(-0.68,0,0.59,1.35,1.3,0.05,ink)
        for i in 0..<6 {box(-0.68,-0.48+Double(i)*0.19,0.65,1.16,0.06,0.08,"0.4 0.43 0.43")}
        box(0.75,0.34,0.6,1.13,0.57,0.16,ink)
        box(0.75,0.34,0.7,0.92,0.33,0.1,"0.46 0.83 0.88")
        for i in 0..<3 {box(0.37+Double(i)*0.37,-0.35,0.66,0.21,0.29,0.17,ink)}
        for x in [-0.85,0.85] {box(x,1.16,0,0.17,0.5,0.23,ink)}
        box(0,1.4,0,1.86,0.2,0.26,ink)
        return Data(output.utf8)
    }()
    static let staged=Entry(path:"_Staging/salvage/models/FieldRadio.obj",blob:Entry.Blob(h:model.digest,size:model.count,parts:[model.digest]))
    static let asset:MacAsset={
        let file:[String:Any]=["path":staged.path,"hash":model.digest,"size":model.count,"destination":"Assets/_Project/Art/Models/salvage/FieldRadio.obj"]
        let body:[String:Any]=["id":"3","assetId":"Salvage radio","role":"3d-modeling","kind":"model","idea":"salvage","head":String(repeating:"b",count:40),"revision":3,"files":[file],"notes":"Raised the handle and moved the tuning knobs clear of the speaker."]
        let data=try! JSONSerialization.data(withJSONObject:body,options:[.sortedKeys])
        return MacAsset(id:"3",body:String(decoding:data,as:UTF8.self),digest:data.digest)
    }()
    static let changeBytes:Data={
        let files:[[String:Any]]=["PickupLabel","PickupRules"].enumerated().map { i,name in
            let path="Assets/UI/Salvage/"+name+".cs"
            let patch="""
            diff --git a/\(path) b/\(path)
            --- a/\(path)
            +++ b/\(path)
            @@ -18,5 +18,8 @@
             public void SetLabel(string name)
             {
                 if (label == null) return;
            -    label.text = name;
            +    var id = owner.Id;
            +    var tag = Format(id);
            +    label.text = tag;
            +    label.color = tint;
             }

            """
            return ["path":path,"status":"modified","bytes":1200+i,"before":String(repeating:"a",count:40),"after":String(repeating:"b",count:40),"insertions":4,"deletions":1,"patch":patch,"binary":false]
        }
        let stages:[[String:Any]]=[["name":"Compile","state":"passed","deferred":0],["name":"EditMode","state":"passed","deferred":0],["name":"PlayMode","state":"warning","deferred":2]]
        let detail:[String:Any]=["id":"labels","title":"Pickup labels","source":"studio/labels/integration","branch":"main","head":String(repeating:"d",count:40),"base":String(repeating:"c",count:40),"checked":time-3000,"tasks":4,"qa":[],"files":files,"checks":[["gate":"revisions","state":"passed","count":0,"stages":stages]]]
        return try! JSONSerialization.data(withJSONObject:detail,options:[.sortedKeys])
    }()
    static let mergeOffer=MacMerge(id:"labels",digest:changeBytes.digest)
    static func readyToMerge()->DesktopActivity.Run {
        let tasks=ids.indices.map{i in DesktopActivity.Step(id:ids[i],title:taskNames[i],role:planRoles[i],status:"done",deps:dependencies[i],summary:nil,attempts:1,retries:0)}
        return DesktopActivity.Run(id:"labels",title:"Pickup labels",gate:"approved",updated:time-3000,revision:nil,review:nil,tasks:tasks,mergeState:"ready to merge")
    }
    static let tools=[("model_from_text","3d-modeling"),("image_generate","2d-ui-design"),("sfx_generate","audio-sound"),("unity_run_tests","qa-telemetry"),("codex","studio")]
    static let sample=Data("Show a marker when a module drops and use the owner number for co-op.".utf8)
    static let doc=Entry(path:"Gameplay.md",blob:Entry.Blob(h:sample.digest,size:sample.count,parts:[sample.digest]))
    static let files=[Entry(path:"FieldRadio.obj",blob:staged.blob),doc]
    static let space:Workspace={
        let manifest=Manifest(v:1,revision:73,parent:"",files:files)
        return Workspace(scope:try! Workspace.scope(for:"Heartjack"),head:Pointer(revision:73,digest:try! JSONEncoder().encode(manifest).digest),manifest:manifest)
    }()
    static func run(plan:Bool=false)->DesktopActivity.Run {
        let steps=ids.indices.map{i in DesktopActivity.Step(id:ids[i],title:taskNames[i],role:planRoles[i],status:["done","done","running","pending"][i],deps:dependencies[i],summary:nil,attempts:1,retries:0)}
        let tasks:[[String:Any]]=ids.indices.map{i in ["id":ids[i],"title":planNames[i],"role":planRoles[i],"detail":"Validate the marker in a crowded encounter.","deps":dependencies[i]]}
        let card:[String:Any]=["title":"Module visibility","summary":"Add a floor marker that stays visible behind nearby characters.","tasks":tasks]
        let data=try! JSONSerialization.data(withJSONObject:["idea":"module","card":card])
        return DesktopActivity.Run(id:plan ? "module":"salvage",title:plan ? "Module visibility":"Salvage pickups",gate:plan ? "awaiting-approval":"approved",updated:time,revision:nil,review:plan ? String(decoding:data,as:UTF8.self):nil,tasks:plan ? []:steps,controlRevision:String(repeating:"a",count:64))
    }
    static let profile=try! Profile.accountProject("5d6f2c91-1883-4ab5-97c7-69f799843049")
    static let tree=try! JSONEncoder().encode(Manifest(v:1,revision:3,parent:"",files:[staged]))
    private static let reconnectClock=NSLock()
    private static var reconnectStart:Date?
    static func openConnections() {
        reconnectClock.withLock {
            if reconnectStart==nil {reconnectStart=Date()}
        }
    }
    static func transport()->Transport {
        Transport(profile:profile,token:"offline-ui-check"){request in
            guard let url=request.url else{throw Issue.invalid}
            let bytes:Data
            if url.path.contains("/desktop-requests/"),ProcessInfo.processInfo.arguments.contains("--check-reconnect") {
                let live=reconnectClock.withLock{reconnectStart.map{Date().timeIntervalSince($0)>6} ?? false}
                var device:[String:Any]=["feed":mac,"label":live ? "Studio Mac":"Old Mac hostname","age":live ? 1:3300,"online":live]
                if live {device["session"]=session}
                bytes=try JSONSerialization.data(withJSONObject:["devices":[device]])
            } else if url.path.contains("/objects/") {
                guard let value=[tree.digest:tree,model.digest:model,sample.digest:sample,changeBytes.digest:changeBytes][url.lastPathComponent] else{throw Issue.invalid}
                bytes=value
            } else if url.path.contains("/files/") {
                bytes=try JSONEncoder().encode(Pointer(revision:3,digest:tree.digest))
            } else if url.path.contains("/desktop-requests/"),
                      let body=request.httpBody,
                      let query=try? JSONSerialization.jsonObject(with:body) as? [String:Any] {
                if query["op"] as? String=="comment-list" {
                    bytes=Data(#"{"comments":[]}"#.utf8)
                } else if query["op"] as? String=="cloud-film-get",query["idea"] as? String=="salvage",
                          let fixture=ProcessInfo.processInfo.environment["MAGS_TEST_VIDEO_RECEIPT"] {
                    let ready=fixture=="ready"
                    var cut:[String:Any]=["id":String(repeating:"7",count:64),"idea":"salvage",
                                          "mode":"narrate","state":ready ? "ready":"rendering"]
                    if ready {
                        let hash=String(repeating:"1",count:64)
                        cut["hash"]=hash;cut["bytes"]=1500;cut["parts"]=[hash]
                        cut["voice"]="ElevenLabs v4";cut["duration"]=45
                    } else {
                        cut["receipt"]="unverified"
                    }
                    bytes=try JSONSerialization.data(withJSONObject:["capable":true,"cut":cut])
                } else if query["op"] as? String=="devices" {
                    let device:[String:Any]=[
                        "feed":mac,"label":"Studio Mac","session":session,"age":1,"online":true,
                        "messageVersion":1,"pauseVersion":1,"reviewVersion":2,
                        "merges":["local":0,"items":[["id":mergeOffer.id,"digest":mergeOffer.digest]]],
                        "assets":["local":0,"items":[["id":asset.id,"body":asset.body,"digest":asset.digest]]],
                    ]
                    bytes=try JSONSerialization.data(withJSONObject:["devices":[device]])
                } else {throw Issue.disabledPreview}
            } else if url.path.hasSuffix("/tool-directory") {
                let list:[[String:Any]]=tools.map{["tool":$0.0,"role":$0.1,"available":$0.0 != "unity_run_tests","schema":[:]]}
                bytes=try JSONSerialization.data(withJSONObject:list)
            } else if url.path.contains("/repository/") {
                let query=request.httpBody.flatMap{try? JSONSerialization.jsonObject(with:$0) as? [String:Any]}
                let source="mac-"+mac
                let list=[(run(),"running"),(run(plan:true),"awaiting approval"),(readyToMerge(),"ready to merge")]
                let rows=try list.map { (task,state) -> [String:Any] in
                    let nodes=try JSONEncoder().encode(task.liveNodes)
                    return ["id":source+"/"+task.id,"source":source,"state":state,"title":task.title,
                            "stamp":task.updated,"nodes":try JSONSerialization.jsonObject(with:nodes)]
                }
                if query?["action"] as? String == "task-execution" {
                    let arguments=ProcessInfo.processInfo.arguments
                    let state=arguments.contains("--check-repair-needed") ? "repair-needed" :
                        arguments.contains("--check-quarantined") ? "quarantined" : nil
                    guard let state,query?["feed"] as? String == mac,query?["idea"] as? String == "salvage",
                          query?["task"] as? String == "ui" else {throw Issue.disabledPreview}
                    bytes=try JSONSerialization.data(withJSONObject:["state":state,"attempt":0])
                } else if let id=query?["run"] as? String {
                    let selected=rows.filter{($0["id"] as? String)==id}
                    let after=query?["after"] as? Int64 ?? 0
                    let history=after==0 && id==source+"/salvage" ? events:[]
                    bytes=try JSONSerialization.data(withJSONObject:[
                        "runs":selected,"sourceSession":session,"events":history,
                    ])
                } else if ProcessInfo.processInfo.arguments.contains("--check-live-list") {
                    bytes=try JSONSerialization.data(withJSONObject:["runs":rows,"events":[]])
                } else {
                    let now=Int64(Date().timeIntervalSince1970*1000)
                    let publisher:[String:Any]=["source":source,"running":1,"total":3,"observed":now,"session":session]
                    bytes=try JSONSerialization.data(withJSONObject:[
                        "runs":rows,"total":3,"sources":[publisher],"revision":String(repeating:"a",count:32),
                        "observed":now,"hasMore":false,"events":[],
                    ])
                }
            } else {throw Issue.disabledPreview}
            return (bytes,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
    }
}

#endif

#if DEBUG && targetEnvironment(simulator)
import SwiftUI
@MainActor struct SimulatorWorkspace:View {
    @StateObject private var studio=Studio.studyWorkspace()
    @EnvironmentObject private var account:AccountCloud
    var body:some View {
        WorkspaceTabs().environmentObject(studio).onAppear {
            if SimulatorStudy.checkRunActions {account.attachStudyWorkspace(studio)}
        }
    }
}
#endif

#if DEBUG && targetEnvironment(simulator)
extension SimulatorStudy {
    static func graph(_ params:[String:Any]) -> [String:Any] {
        let revision = String(repeating:"b",count:64)
        let file = "Assets/Gameplay/CrewMotor.cs"
        switch params["op"] as? String {
        case "status","refresh":
            return ["state":"indexed","revision":revision,"manifest":String(repeating:"a",count:64),
                    "number":17,"counts":["files":52,"edges":89,"symbols":24,"issues":1,"unknown":3]]
        case "inspect":
            let root:[String:Any] = ["name":"Crew","active":true,"tag":"Player","layerIndex":8,
                                     "components":[["type":"Transform"],["type":"CrewMotor"]],"children":[]]
            return ["revision":revision,"state":"available","origin":"serialized-asset","verification":false,
                    "result":["source":"prefab:Assets/Prefabs/Crew.prefab","roots":[root]]]
        case "search":
            return ["revision":revision,"total":1,"truncated":false,"results":[["symbol","CrewMotor",file]]]
        default:
            return ["revision":revision,"total":1,"truncated":false,
                    "results":[["Assets/Prefabs/Crew.prefab",file,"serialized","source"]]]
        }
    }
}
#endif
