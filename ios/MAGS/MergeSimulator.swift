#if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
import SwiftUI

// This build has a separate entry point. Never construct the paired app,
// examine an installed profile or fall through to a network client.
@main struct MergeSimulatorApp:App {
    var body:some Scene {
        WindowGroup {
            if Bundle.main.bundleIdentifier=="studio.mags.companion.mergefixture",
               ProcessInfo.processInfo.arguments.contains("--verify-merge") {
                MergeSimulatorScreens().preferredColorScheme(.dark).tint(.linkBlue)
            } else {
                Text("Offline merge fixture disabled")
            }
        }
    }
}

@MainActor final class MergeSimulator:ObservableObject {
    enum Screen:Hashable {case file,repair}
    @Published var path:[Screen]=[]
    let project="SignalPier"
    let idea="idea-beacon"
    let feed="10000000-0000-4000-8000-000000000001"
    let session="20000000-0000-4000-8000-000000000002"
    let scope:String
    let detail:MacMerge.Detail
    let initial,replacement:MacMerge
    let repair:RepairOffer
    let beforeHash:String
    private let reads:[String:Data]
    private(set) var ticket:String?
    private var readCount=0
    private var step=0
    private var summaries=Set<String>()
    func claimSummary()->Bool {
        ["review","held"].contains(next) && summaries.insert(next).inserted
    }
    private let sequence=["ready","changed","lfs","review","lost","away","held","rejected"]
    private let suite="MAGS.MergeSimulator."+UUID().uuidString
    var next:String {step<sequence.count ? sequence[step]:"done"}

    init() {
        scope=try! Workspace.scope(for:project)
        let old=Data("icon".utf8)
        beforeHash=old.digest
        let patch="--- /dev/null\n+++ b/file1\n@@ -0,0 +1,3 @@\n+version https://git-lfs.github.com/spec/v1\n+oid sha256:\(Data("Icon".utf8).digest)\n+size 4\n"
        let file:[String:Any]=["path":"Assets/Beacon.png","status":"added","bytes":126,"binary":false,
                              "after":"7e76bda4bf6ec041ef13aaf450f03782c45e6a16","patch":patch,"insertions":3,"deletions":0]
        let code:[String:Any]=["path":"Assets/Beam.cs","status":"modified","before":String(repeating:"b",count:40),
            "after":String(repeating:"f",count:40),"bytes":23,"binary":false,"insertions":1,"deletions":1,
            "patch":"--- a/file0\n+++ b/file1\n@@ -1 +1 @@\n-int power = 1;\n+int power = 2;\n"]
        let proposal:[String:Any]=["id":idea,"stage":"review","binding":String(repeating:"5",count:64),
            "snapshot":String(repeating:"6",count:64),"at":1760000000000 as Int64,
            "files":[["path":"Assets/Beam.cs","change":"conflict","local":code["before"]!,"committed":code["after"]!]],
            "reason":"conflict","role":"unity-systems","agent":"resolve","task":"light","choices":["task"],"qa":true,"advice":[]]
        let raw=try! JSONSerialization.data(withJSONObject:proposal,options:[.sortedKeys])
        repair=RepairOffer(id:idea,digest:raw.digest,stage:"review")
        _=try! repair.verified(raw)
        var merge:[String:Any]=["id":idea,"title":"Light the pier beacon","source":"studio/"+idea+"/integration",
            "branch":"main","base":String(repeating:"1",count:40),"head":String(repeating:"2",count:40),
            "checked":1760000000000 as Int64,"tasks":2,"qa":["Beam and icon verified."],"files":[file,code],
            "checks":[["gate":"revisions","state":"passed","count":0] as [String:Any]]]
        let bytes=try! JSONSerialization.data(withJSONObject:merge,options:[.sortedKeys])
        initial=MacMerge(id:idea,digest:bytes.digest)
        detail=try! initial.verified(bytes)
        merge["head"]=String(repeating:"3",count:40)
        let changed=try! JSONSerialization.data(withJSONObject:merge,options:[.sortedKeys])
        replacement=MacMerge(id:idea,digest:changed.digest)
        let changedDetail=try! replacement.verified(changed)
        precondition(changedDetail.head != detail.head && changedDetail.base==detail.base)
        let tree=try! Workspace.scope(for:detail.treeName(project:project))
        let entry=Entry(path:"Assets/Beacon.png",blob:.init(h:old.digest,size:old.count,parts:[old.digest]))
        let manifest=try! JSONEncoder().encode(Manifest(v:1,revision:1,parent:"",files:[entry]))
        reads=["objects/"+scope+"/"+initial.digest:bytes,"objects/"+scope+"/"+repair.digest:raw,
               "files/"+tree:try! JSONEncoder().encode(Pointer(revision:1,digest:manifest.digest)),
               "objects/"+tree+"/"+manifest.digest:manifest]
    }

    lazy var studio:Studio = {
        let profile=Profile(api:"https://mags-fixture.offline.workers.dev",origin:"https://fixture.auth.us-east-1.amazoncognito.com",
                            clientId:"offlinefixture",commit:scope)
        let transport=Transport(profile:profile,token:"fixture"){[weak self] req in
            guard let self else{throw Issue.stale}
            return try await MainActor.run {try self.reply(req)}
        }
        let app=Studio(mergeSimulator:transport,defaults:UserDefaults(suiteName:suite)!)
        app.workspaceName=project
        app.space=Workspace(scope:scope,head:.init(revision:1,digest:Data("fixture".utf8).digest),
                            manifest:.init(v:1,revision:1,parent:"",files:[]))
        app.devices=[owner(initial)]
        return app
    }()

    func owner(_ merge:MacMerge?=nil,receipt:DesktopDevice.Receipt?=nil)->DesktopDevice {
        var d=DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Pier Mac",session:session,online:true,age:1,last:receipt)
        if let merge {d.merges = .init(items:[merge],local:0)}
        else {d.repairs=[repair]}
        return d
    }

    private func reply(_ request:URLRequest)throws->(Data,URLResponse) {
        let url=request.url!
        let prefix="https://mags-fixture.offline.workers.dev/v1/projects/staging/"
        precondition(url.absoluteString.hasPrefix(prefix))
        let key=String(url.absoluteString.dropFirst(prefix.count))
        if request.httpMethod=="GET",let body=reads[key] {
            readCount+=1
            return (body,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        // Only an in-memory Apply may reach this point. Simulate losing its response.
        precondition(request.httpMethod=="POST" && key=="desktop-requests/"+scope+"/"+feed && ticket==nil && next=="lost")
        let body=try JSONDecoder().decode([String:String].self,from:request.httpBody!)
        let id=body["id"]!
        precondition(UUID(uuidString:id) != nil && body==["id":id,"op":"repair-apply","session":session,"digest":repair.digest,"idea":idea])
        ticket=id
        throw URLError(.networkConnectionLost)
    }

    // The isolated runner acknowledges a marker only after copying that screen.
    // The marker is a fixed stage name, never a request body or an instruction.
    func capture(_ name:String,enabled:Bool,held:Bool=false,reason:String="") async {
        precondition(next==name)
        let dir=URL.documentsDirectory
        let evidence:[String:Any]=["stage":name,"enabled":enabled,"held":held,"reason":reason,
            "reads":readCount,"posts":ticket==nil ? 0:1,"ticketHash":ticket.map{Data($0.utf8).digest} ?? ""]
        let receipt=dir.appending(path:name+".json")
        precondition(!FileManager.default.fileExists(atPath:receipt.path))
        try! await Task.sleep(for:.milliseconds(800))
        try! JSONSerialization.data(withJSONObject:evidence,options:[.sortedKeys]).write(to:receipt,options:.atomic)
        let marker=dir.appending(path:name+".ack")
        for _ in 0..<450 {
            if (try? Data(contentsOf:marker))==Data(name.utf8) {
                step+=1
                if next=="done" {
                    studio.testRepairDefaults?.removePersistentDomain(forName:suite)
                    try! Data("complete".utf8).write(to:dir.appending(path:"finished"),options:.atomic)
                }
                return
            }
            try! await Task.sleep(for:.milliseconds(100))
        }
        fatalError("Offline capture timeout")
    }
}
#endif
