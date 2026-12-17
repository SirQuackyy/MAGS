import Foundation

@main enum PhoneWorkspaceTests {
    static func main() async throws {
        let profile=try Profile.accountProject(UUID().uuidString.lowercased())
        let bytes=Data("A note".utf8)
        let file=Entry(path:"Note.md",blob:Entry.Blob(h:bytes.digest,size:bytes.count,parts:[bytes.digest]))
        let manifest=Manifest(v:1,revision:4,parent:"",files:[file])
        let scope=try Workspace.scope(for:"Heartjack")
        let space=Workspace(scope:scope,head:Pointer(revision:4,digest:try JSONEncoder().encode(manifest).digest),manifest:manifest)
        let feed=UUID().uuidString.lowercased(),session=UUID().uuidString.lowercased()
        let mac=DesktopDevice(messageVersion:1,reviewVersion:2,tool:nil,feed:feed,label:"Mac",session:session,online:true,age:1,last:nil)
        let brief=try AgentRequest(id:UUID(),workspace:space,profile:profile,mac:mac,planning:true,text:"Add a number",context:file)
        try brief.check(space,profile:profile,devices:[mac])
        let moved=Workspace(scope:scope,head:Pointer(revision:5,digest:bytes.digest),manifest:manifest)
        do {try brief.check(moved,profile:profile,devices:[mac]);fatalError("Accepted a changed checkpoint")} catch Issue.stale {}
        do {try brief.check(space,profile:profile,devices:[]);fatalError("Accepted a missing Mac")} catch Issue.stale {}
        let journal=Journal(file:FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
        let store=DeliveryLedger(journal)
        defer{try? FileManager.default.removeItem(at:store.file)}
        var row=RequestRecord(brief,mac:mac)
        try store.save([row])
        let saved=try store.read()
        precondition(saved==[row] && saved[0].uncertain)
        row.reconcile([.init(id:row.id,op:"message-task",state:"started")])
        precondition(row.state==nil)
        row.reconcile([.init(id:row.id,op:"start",state:"queued")])
        precondition(row.uncertain)
        row.reconcile([.init(id:row.id,op:"start",state:"started")])
        row.reconcile([.init(id:row.id,op:"start",state:"failed")])
        precondition(!row.uncertain && row.state=="started")
        let task=DesktopActivity.Step(id:"ui",title:"Show number",role:"UI",status:"running",deps:[],summary:nil,attempts:1,retries:0)
        let run=DesktopActivity.Run(id:"game",title:"Game",gate:"approved",updated:1,revision:nil,review:nil,tasks:[task],controlRevision:bytes.digest)
        let token=UUID()
        let api=Transport(profile:profile,token:"fixture") { req in
            let url=req.url!
            precondition(url.path.hasSuffix("/desktop-requests/"+scope+"/"+feed))
            let input=try JSONDecoder().decode([String:String].self,from:req.httpBody!)
            var body:[String:Any]=[:]
            switch input["op"] {
            case "message-task":
                precondition(input["session"]==session && input["idea"]==run.id && input["task"]=="ui")
                precondition(input["digest"]==bytes.digest && input["prompt"]=="Please add a number")
                body=["op":"message-task","id":token.uuidString.lowercased(),"state":"queued"]
            case "comment-add":
                precondition(input["body"]=="Check this line" && input["id"]==token.uuidString.lowercased())
                precondition(input["revision"]==bytes.digest && input["change"]==space.head.digest)
                body=["comments":[["id":token.uuidString,"body":"Check this line","created":1]]]
            case "comment-delete","comment-list":
                precondition((input["op"]=="comment-delete") == (input["id"] != nil))
                body=["comments":[]]
            default:fatalError("Unexpected command")
            }
            return (try JSONSerialization.data(withJSONObject:body),HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let reply=try await api.messageTask(id:token,text:" Please add a number ",task:"ui",run:run,device:mac,in:space)
        precondition(reply.state=="queued")
        var old=mac
        old.messageVersion=nil
        for (device,name) in [(old,"ui"),(mac,"other")] {
            do {_=try await api.messageTask(id:token,text:"Hi",task:name,run:run,device:device,in:space);fatalError("Wrong recipient")} catch Issue.stale {}
        }
        let comments=try await api.reviewComments(scope:scope,feed:feed,revision:bytes.digest,change:space.head.digest,adding:"Check this line",id:token)
        precondition(comments.first?.id==token)
        _=try await api.reviewComments(scope:scope,feed:feed,revision:bytes.digest,change:space.head.digest,id:token)
        _=try await api.reviewComments(scope:scope,feed:feed,revision:bytes.digest,change:space.head.digest)
        let passes=MergeCheck.Stage(name:"Compile",state:.passed,deferred:0)
        let deferred=MergeCheck.Stage(name:"EditMode",state:.warning,deferred:2)
        let blocked=MergeCheck.Stage(name:"PlayMode",state:.blocked,deferred:0)
        var check=MergeCheck(gate:.revisions,state:.passed,count:0,stages:[passes,deferred])
        precondition(MergeCheck.valid([check],ready:true))
        check.stages=[passes,passes]
        precondition(!MergeCheck.valid([check],ready:true))
        check.stages=[passes,deferred,blocked]
        precondition(!MergeCheck.valid([check],ready:true))
        precondition(!MergeCheck.Stage(name:"EditMode",state:.passed,deferred:1).valid)
        #if WORKSPACE_FIXTURES
        let a=SimulatorStudy.run(),b=SimulatorStudy.run(plan:true),c=SimulatorStudy.readyToMerge()
        let device=DesktopActivity(v:1,feed:feed,items:[a,b,c])
        let running=LiveRun(id:"mac-"+feed+"/"+a.id,title:a.title,state:"running",source:"mac-"+feed,stamp:a.updated+1,nodes:nil)
        let merged=LiveRun(id:"mac-"+feed+"/"+c.id,title:c.title,state:"merged",source:"mac-"+feed,stamp:c.updated,nodes:nil)
        let cloudJob=Job(id:"quick",state:"failed",commit:"",input:"",revision:1,index:0,plan:[],outputs:[])
        let cloudLive=LiveRun(id:"cloud/quick",title:"Quick",state:"running",source:"cloud",stamp:50,nodes:nil)
        let rows=RunEntry.entries(desktops:[device],flows:[],jobs:[cloudJob],live:[running,merged,cloudLive])
        precondition(rows.count==4 && Set(rows.map(\.id)).count==4)
        precondition(rows.first(where:{$0.id==running.id})?.group == .active)
        precondition(rows.first(where:{$0.title==b.title})?.group == .review)
        precondition(rows.first(where:{$0.id==merged.id})?.group == .history)
        precondition(rows.first(where:{$0.id==cloudLive.id})?.group == .issues)
        precondition(rows.first(where:{$0.id==cloudLive.id})?.stream?.id == cloudLive.id)
        precondition(rows.filter{$0.matches("module STUDIO",device:"Studio Mac")}.count==1)
        precondition(RunGroup.classify("planning-failed") == .issues && RunGroup.classify("architecture check blocked") == .issues)
        precondition(RunGroup.classify("ready to merge") == .review && RunGroup.classify("checking merge") == .active)
        precondition(RunGroup.classify("waiting for dependencies") == .active && RunGroup.classify("tasks complete") == .history)
        // The same cloud task can appear in the job ledger, a verified plan
        // and live output. One link must retain the stream and plan review.
        let spec=WorkflowRecord.BlueprintData(title:"Update assets",summary:"",tasks:[],critique:[])
        let value=WorkflowRecord(gate:"awaiting-approval",idea:"",blueprintDigest:bytes.digest,source:cloudJob.id,sequence:nil,blueprint:spec,execution:nil,standaloneAsset:nil)
        let plan=WorkspaceWorkflow(report:"proposal",entry:file,value:value)
        let combined=RunEntry.entries(desktops:[],flows:[plan],jobs:[cloudJob],live:[cloudLive])
        precondition(combined.count==1 && combined[0].title==spec.title && combined[0].group == .review && combined[0].stream?.id==cloudLive.id)
        let removed=DesktopActivity(v:1,feed:feed,items:[],removed:[a.id])
        precondition(RunEntry.entries(desktops:[removed],flows:[],jobs:[],live:[running]).isEmpty)
        print("PASS unified runs • exclusive groups, source identity, merge transitions and search")
        let offline=SimulatorStudy.transport()
        guard let asset=SimulatorStudy.asset.detail else{fatalError("Invalid offer")}
        let tree=try await offline.workspace(named:asset.treeName(project:"Heartjack"))
        let files=try asset.matchingFiles(in:tree)
        let contents=try await offline.contents(files[0],in:tree)
        precondition(contents==SimulatorStudy.model)
        let details=try SimulatorStudy.mergeOffer.verified(SimulatorStudy.changeBytes)
        precondition(details.files.count==2 && details.checks?.first?.stages?.last?.deferred==2)
        precondition(SimulatorStudy.run(plan:true).plan?.card.tasks.count==4)
        _=try await offline.toolDirectory()
        let id="mac-"+SimulatorStudy.mac+"/salvage"
        let page=try await offline.repository(scope:scope,query:["action":"live","run":id,"after":0])
        let latest=try JSONDecoder().decode(LivePage.self,from:JSONSerialization.data(withJSONObject:page))
        var timeline=LiveTimeline()
        try timeline.apply(latest,scope:scope,initial:latest.runs[0])
        precondition(timeline.messages.count==4 && timeline.run?.id==id)
        print("PASS offline UI data • verified asset, merge, plan, tool catalog and conversation")
        #endif
        print("PASS phone workspace • checkpoints, receipts, delivery, comments, capabilities and merge stages")
    }
}
