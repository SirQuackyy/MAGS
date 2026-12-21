import Foundation

// Desktop-only doubles keep this contract away from the system browser and Keychain.
struct Credential { let subject,access:String; let expires:Date }
enum KeyStore {
    static func load(_ key:String) -> Credential? { fatalError() }
    static func delete(_ key:String) throws { fatalError() }
    static func save(_ grant:Credential,key:String) throws { fatalError() }
}
struct SignIn {
    func login(_ p:Profile) async throws -> Credential { fatalError() }
    func renew(_ p:Profile,old:Credential) async throws -> Credential { fatalError() }
}

@main struct Reconnect {
    @MainActor static func livePresence(_ profile:Profile) async throws {
        let app=Studio(),scope=String(repeating:"a",count:40)
        app.space=Workspace(scope:scope,head:.init(revision:1,digest:String(repeating:"d",count:64)),
                            manifest:Manifest(v:1,revision:1,parent:"",files:[]))
        let feeds=(0..<2).map{_ in UUID().uuidString.lowercased()}
        var sessions=feeds.map{_ in UUID().uuidString.lowercased()}
        var ages=[0,74]
        var sawDeviceQuery=false,sawActivityQuery=false
        app.testTransport=Transport(profile:profile,token:"fixture") { req in
            let url=req.url!
            precondition(req.httpMethod=="POST")
            let response:[String:Any]
            if url.path.contains("/desktop-requests/") {
                sawDeviceQuery=true
                let rows=feeds.indices.map{i in ["feed":feeds[i],"session":sessions[i],"label":"Desktop","online":true,"age":ages[i]] as [String:Any]}
                response=["devices":rows]
            } else {
                precondition(url.path.hasSuffix("/repository/"+scope))
                sawActivityQuery=true
                let sources=feeds.indices.map{i in ["source":"mac-"+feeds[i],"running":1,"total":1,"observed":1000,"session":sessions[i]] as [String:Any]}
                let rows=feeds.map{feed in ["source":"mac-"+feed,"id":"mac-"+feed+"/same","title":"Demo","state":"running","stamp":10] as [String:Any]}
                response=["runs":rows,"sources":sources,"revision":String(repeating:"e",count:32),"total":2,"observed":1001,"hasMore":false]
            }
            return (try JSONSerialization.data(withJSONObject:response),HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        await app.pollDesktops()
        await app.pollWorkflows()
        precondition(sawDeviceQuery && sawActivityQuery && app.devices.count==2)
        app.deviceCheck=Date().addingTimeInterval(-2)
        precondition(app.confirmedDesktopCount==nil)
        ages=[0,1]
        await app.pollDesktops()
        precondition(app.confirmedDesktopCount==2)
        sessions[1]=UUID().uuidString.lowercased()
        await app.pollDesktops()
        precondition(app.confirmedDesktopCount==nil)
        await app.pollWorkflows()
        precondition(app.confirmedDesktopCount==2)
        app.suspendDesktops()
        precondition(app.confirmedDesktopCount==nil && app.liveIndex==nil)
        print("PASS • heartbeat expiry, two desktop sessions, replacement, reconciled activity and suspension")
    }
    @MainActor static func syncPreferences(_ profile:Profile) async throws {
        let scope=String(repeating:"c",count:40),feed=UUID().uuidString.lowercased()
        let edit=PreferenceEdit(feed:feed,name:"autoResolve",value:1,version:12,stamp:UUID())
        var requests=0
        let api=Transport(profile:profile,token:"fixture"){ request in
            let data=try JSONSerialization.jsonObject(with:request.httpBody!) as! [String:Any]
            precondition(request.url!.path.hasSuffix("/"+scope+"/"+feed))
            precondition(data["op"] as? String=="settings-edit" && data["name"] as? String==edit.name)
            precondition(data["value"] as? Int==1 && data["version"] as? Int==12)
            requests+=1
            let reply=PreferencePage(revision:13,fields:[
                "autoResolve":.init(value:0,version:13,pending:1),
                "scriptLimit":.init(value:30,version:11,pending:5),
                "assetLimit":.init(value:30,version:12)])
            return (try JSONEncoder().encode(reply),HTTPURLResponse(url:request.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let page=try await api.preferences(scope:scope,feed:feed,edit:edit)
        precondition(page.fields["autoResolve"]?.pending==1)
        var cache=PreferenceCache()
        cache.receive(page,feed:feed)
        cache.receive(PreferencePage(revision:12,fields:[:]),feed:feed)
        precondition(cache.pages[feed]==page)
        cache.outbox[edit.id]=edit
        let saved=try JSONDecoder().decode(PreferenceCache.self,from:JSONEncoder().encode(cache))
        precondition(saved.outbox[edit.id]==edit)
        precondition(page.fields.count==1 && page.valid(for:feed))
        var legacy=saved
        let other=UUID().uuidString.lowercased()
        legacy.pages[other]=PreferencePage(revision:7,fields:[
            "assetLimit":.init(value:30,version:3),"parallel":.init(value:4,version:7)])
        legacy.conflicts.insert(edit.id)
        for name in ["assetLimit","scriptLimit"] {
            precondition(!PreferencePage.accepts(name,30,feed:feed))
            let obsolete=PreferenceEdit(feed:other,name:name,value:5,version:3,stamp:UUID())
            legacy.outbox[obsolete.id]=obsolete
            legacy.conflicts.insert(obsolete.id)
        }
        legacy.discardRetiredLimits()
        precondition(legacy.pages[other]?.fields.count==1 && legacy.pages[other]?.fields["parallel"]?.value==4)
        precondition(legacy.outbox==saved.outbox && legacy.conflicts==[edit.id])
        let bad=PreferencePage(revision:4,fields:["unknown":.init(value:0,version:4)])
        precondition(!bad.currentFields(for:feed).valid(for:feed))
        for target in [PreferencePage.cloud,UUID().uuidString.lowercased()] {
            do { _=try await api.preferences(scope:scope,feed:target,edit:edit);preconditionFailure() }catch Issue.invalid {}
        }
        precondition(requests==1 && !page.valid(for:PreferencePage.cloud))
        precondition(!PreferencePage.accepts("credentials",1,feed:feed))
        precondition(!PreferencePage.accepts("parallelJobs",33,feed:PreferencePage.cloud))
        precondition(PreferencePage.accepts("parallelJobs",0,feed:PreferencePage.cloud))
        print("PASS • scoped preference edits, cached offline changes, pending state and stale snapshots")
    }
    @MainActor static func activityPolling(_ profile:Profile) async throws {
        let studio=Studio()
        let feed=UUID().uuidString.lowercased()
        let scope=String(repeating:"a",count:40)
        let session=UUID().uuidString.lowercased()
        func mac(_ session:String,age:Int=1)->DesktopDevice {
            DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Mac",session:session,online:true,age:age,last:nil)
        }
        studio.space=Workspace(scope:scope,head:Pointer(revision:1,digest:Data("1".utf8).digest),
                               manifest:Manifest(v:1,revision:1,parent:"",files:[]))
        studio.devices=[mac(session)]
        studio.deviceCheck=Date()
        let source="mac-"+feed
        var state="approved"
        var fail=false
        studio.testTransport=Transport(profile:profile,token:"fixture"){ request in
            if fail {throw Issue.server(503)}
            let row:[String:Any]=["id":source+"/work","title":"Work","source":source,"state":state,"stamp":123]
            let bytes=try JSONSerialization.data(withJSONObject:["runs":[row],"events":[]] as [String:Any])
            return (bytes,HTTPURLResponse(url:request.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        await studio.pollWorkflows()
        precondition(studio.hasMacUpdates && studio.confirmedDesktopCount==nil)
        precondition(studio.runningDesktops.isEmpty)
        let queued=studio.desktopProgress[0]
        precondition(studio.hasUpdate(for:queued))
        state="running"
        await studio.pollWorkflows()
        precondition(studio.runningDesktops.count==1 && !studio.hasUpdate(for:queued))
        let running=studio.runningDesktops[0]
        precondition(studio.hasUpdate(for:running))
        studio.devices=[mac(UUID().uuidString.lowercased())]
        precondition(!studio.hasMacUpdates && !studio.hasUpdate(for:running))
        await studio.pollWorkflows()
        precondition(studio.hasMacUpdates)
        studio.deviceCheck=Date().addingTimeInterval(-76)
        precondition(!studio.hasMacUpdates)
        studio.deviceCheck=Date()
        fail=true
        await studio.pollWorkflows()
        precondition(!studio.hasMacUpdates && studio.liveDelayed)
        studio.suspendDesktops()
        precondition(!studio.hasMacUpdates && studio.liveIndex==nil)
        print("PASS • live list transitions, session replacement, stale heartbeat, failed refresh and suspension")
    }
    @MainActor static func reviewBoard(_ profile:Profile) async throws {
        let app=Studio()
        let scope=String(repeating:"a",count:40)
        let feed=UUID().uuidString.lowercased()
        let report="cloud-"+UUID().uuidString.lowercased()
        let card: [String:Any]=["title":"Check","summary":"Review","tasks":[],"critique":[]]
        let waiting=try JSONSerialization.data(withJSONObject:["gate":"awaiting-approval","idea":"idea-1",
            "blueprintDigest":String(repeating:"c",count:64),"blueprint":card])
        let desktop=try JSONSerialization.data(withJSONObject:["v":1,"feed":feed,"items":[["id":"idea-1",
            "gate":"awaiting-approval","title":"Orchard","updated":1,"tasks":[]] as [String:Any]]])
        let objects=[waiting.digest:waiting,desktop.digest:desktop]
        func file(_ path:String,_ body:Data) -> Entry {
            Entry(path:path,blob:.init(h:body.digest,size:body.count,parts:[body.digest]))
        }
        let files=[file("Docs/Blueprints/"+report+".json",waiting),file("Docs/Studio/Desktop/"+feed+".json",desktop)]
        func workspace(_ files:[Entry],_ revision:Int) -> Workspace {
            Workspace(scope:scope,head:Pointer(revision:revision,digest:Data(String(revision).utf8).digest),
                manifest:Manifest(v:1,revision:revision,parent:"",files:files))
        }
        app.space=workspace(files,1)
        var reads=0
        app.testTransport=Transport(profile:profile,token:"fixture") { req in
            let url=req.url!
            precondition(req.httpMethod=="GET")
            reads+=1
            return (objects[url.lastPathComponent]!,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        await app.refreshReviewIndex()
        precondition(app.reviewCount==2 && reads==2)
        app.space=workspace(files+[file("Docs/other.md",Data("change".utf8))],2)
        await app.refreshReviewIndex()
        precondition(app.reviewCount==2 && reads==2)
        app.devices=[DesktopDevice(reviewVersion:2,tool:.init(local:true,id:nil,body:nil,digest:nil),
            feed:feed,label:"Mac",session:UUID().uuidString.lowercased(),online:true,age:1,last:nil)]
        precondition(app.reviewCount==3)
        precondition(app.reviewSummary.phone==1 && app.reviewSummary.mac==2 && app.reviewSummary.waiting==0)
        let step:[String:Any]=["id":"qa","role":"qa-telemetry","title":"Verify the route","detail":"Play a round.","deps":[] as [String]]
        let plan=try JSONSerialization.data(withJSONObject:["idea":"idea-2","card":["title":"Orchard","summary":"Plan","tasks":[step]]])
        let pending=DesktopActivity.Run(id:"idea-2",title:"Orchard",gate:"awaiting-approval",updated:1,revision:nil,review:String(decoding:plan,as:UTF8.self),tasks:[])
        let monitor=ReviewIndex(scope:scope,entries:[],cloud:[],desktop:[DesktopActivity(v:1,feed:feed,items:[pending])])
        precondition(monitor.containsPlan(pending,feed:feed,scope:scope))
        precondition(!monitor.containsPlan(pending,feed:UUID().uuidString,scope:scope))
        precondition(!monitor.containsPlan(pending,feed:feed,scope:String(repeating:"f",count:40)))
        let edited=DesktopActivity.Run(id:pending.id,title:pending.title,gate:pending.gate,updated:2,revision:nil,review:pending.review?.replacingOccurrences(of:"Play a round.",with:"Play two rounds."),tasks:[])
        precondition(edited.plan != nil && !monitor.containsPlan(edited,feed:feed,scope:scope))
        func graph(_ deps:[String]) -> DesktopCard.Card {
            .init(title:"Test",summary:"Graph",tasks:[.init(id:"qa",title:"Check",role:"qa-telemetry",detail:"Play",deps:deps)],risks:nil,constraints:nil)
        }
        precondition(graph([]).validGraph && !graph(["qa"]).validGraph && !graph(["missing"]).validGraph)
        let noDevice=ReviewSummary(jobs:[],devices:[],index:monitor)
        precondition(noDevice.waiting==1 && noDevice.phone==0 && noDevice.mac==0)
        let body="Approve this one call"
        let tool=DesktopDevice.ToolPrompt(local:false,id:UUID().uuidString.lowercased(),body:body,digest:Data(body.utf8).digest)
        func device(_ last:DesktopDevice.Receipt?)->DesktopDevice {
            DesktopDevice(reviewVersion:2,tool:tool,feed:feed,label:"Mac",session:UUID().uuidString.lowercased(),online:true,age:2,last:last)
        }
        let ready=ReviewSummary(jobs:[],devices:[device(nil)],index:monitor)
        precondition(ready.phone==2 && ready.waiting==0 && ready.mac==0)
        let busy=ReviewSummary(jobs:[],devices:[device(.init(id:UUID().uuidString.lowercased(),op:"start",state:"queued"))],index:monitor)
        precondition(busy.phone==0 && busy.waiting==2)
        app.suspendDesktops()
        precondition(app.devices.isEmpty && app.deviceCheck==nil && app.reviewSummary.total==2)
        app.devices=[device(nil)]
        print("PASS • review routing separates ready, private, incomplete, disconnected and busy Mac decisions")
        app.space=workspace([],3)
        await app.refreshReviewIndex()
        precondition(app.reviewCount==1)
        app.space=nil
        precondition(app.reviewCount==0 && app.reviewIndex==nil && app.devices.isEmpty)
        print("PASS • review count combines pending tool, cloud and Mac decisions, reuses verified records and clears on switch")
    }
    @MainActor static func repairProgress(_ profile:Profile) async throws {
        let app=Studio()
        let feed=UUID().uuidString.lowercased(),session=UUID().uuidString.lowercased()
        let scope=String(repeating:"a",count:40)
        let base=Workspace(scope:scope,head:Pointer(revision:1,digest:String(repeating:"c",count:64)),manifest:Manifest(v:1,revision:1,parent:"",files:[]))
        let run=DesktopActivity.Run(id:"idea",title:"Test",gate:"approved",updated:1,revision:nil,review:nil,
            tasks:[.init(id:"test",title:"Checks",role:"qa",status:"done",deps:[],summary:"Done",attempts:1,retries:0)],mergeState:"merge blocked")
        let index=ReviewIndex(scope:scope,entries:[],cloud:[],desktop:[.init(v:1,feed:feed,items:[run])])
        let raw:[String:Any]=["id":"idea","stage":"inspected","binding":String(repeating:"b",count:64),"snapshot":String(repeating:"c",count:64),
            "at":1,"files":[["change":"new","path":"Assets/New.cs"]],"reason":"edits","role":"unity-systems","agent":"","task":"","choices":[],"qa":true,"advice":[]]
        let bytes=try JSONSerialization.data(withJSONObject:raw)
        let offer=RepairOffer(id:"idea",digest:bytes.digest,stage:"inspected")
        var host=DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Desktop",session:session,online:true,age:1,last:nil)
        host.repairs=[offer]
        app.space=base;app.devices=[host]
        precondition(ReviewSummary(jobs:[],devices:[host],index:index).phone==1)
        precondition(ReviewSummary(jobs:[],devices:[host],index:index).waiting==0)
        var paused=run;paused.manualPause=true
        precondition(!paused.canRepair(on:host,feed:feed) && !run.canRepair(on:host,feed:"wrong"))
        precondition(index.allowsRepair(offer,on:host))
        var merged=run;merged.mergeState="merged"
        for bad in [[paused],[merged],[run,run],[]] {
            let moved=ReviewIndex(scope:scope,entries:[],cloud:[],desktop:[.init(v:1,feed:feed,items:bad)])
            precondition(!moved.allowsRepair(offer,on:host))
        }
        var scans=0,posts=0,reads=0,ticket=""
        app.testTransport=Transport(profile:profile,token:"fixture"){ req in
            let url=req.url!
            func reply(_ data:Data)->(Data,HTTPURLResponse){(data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)}
            if req.httpMethod=="GET"{reads+=1;return reply(bytes)}
            let query=try JSONDecoder().decode([String:String].self,from:req.httpBody!)
            if query["op"]=="repair-inspect" {
                ticket=query["id"]!;posts+=1
                return try reply(JSONSerialization.data(withJSONObject:["op":"repair-inspect","state":"queued","id":ticket]))
            }
            precondition(query["op"]=="devices")
            scans+=1
            let stage=scans==1 ? "working":"inspected"
            let row:[String:Any]=["reviewVersion":2,"feed":feed,"label":"Desktop","session":session,"online":true,"age":1,
                "last":["id":ticket,"state":"started","op":"repair-inspect"],
                "repairs":[["id":"idea","stage":stage,"digest":String(repeating:scans==1 ? "d":"e",count:64)]]]
            return try reply(JSONSerialization.data(withJSONObject:["devices":[row]]))
        }
        let result=try await app.repairDetail(offer,feed:feed,scope:scope,session:session)
        _=try await app.repairDetail(offer,feed:feed,scope:scope,session:session)
        precondition(reads==1 && result.primaryAction=="repair-plan" && result.different==1)
        for _ in 0..<2 {app.sendRepair("repair-inspect",offer:offer,owner:host,target:host,base:base)}
        let key=feed+"/idea"
        precondition(app.repairRequests[key]?.progress=="Sending request…")
        for _ in 0..<100 where scans==0 {try await Task.sleep(for:.milliseconds(10))}
        precondition(scans==1 && app.repairRequests[key]?.pending==true)
        for _ in 0..<250 where app.repairRequests[key] != nil {try await Task.sleep(for:.milliseconds(10))}
        precondition(posts==1 && scans==2 && app.repairRequests[key]==nil)
        do{_=try await app.repairDetail(offer,feed:feed,scope:scope,session:session);fatalError("Reused a stale comparison")}catch Issue.stale{}
        print("PASS • repair inbox routing, verified cache, duplicate tap, sending, started, completed and stale comparison")
    }
    @MainActor static func lostRepair(_ profile:Profile) async throws {
        let suite="mags-repair-tests-"+UUID().uuidString
        let defaults=UserDefaults(suiteName:suite)!
        defer{defaults.removePersistentDomain(forName:suite)}
        let feed=UUID().uuidString.lowercased(),session=UUID().uuidString.lowercased()
        let scope=String(repeating:"d",count:40),idea="idea-lamp",key=feed+"/"+idea
        let row:[String:Any]=["path":"Assets/Lamp.cs","change":"conflict","local":String(repeating:"a",count:40),
                             "committed":String(repeating:"b",count:40)]
        let raw:[String:Any]=["id":idea,"stage":"review","binding":String(repeating:"b",count:64),
            "snapshot":String(repeating:"c",count:64),"at":1,"files":[row],"reason":"conflict",
            "role":"unity-systems","agent":"resolve","task":"light","choices":["task"],"qa":true,"advice":[]]
        let bytes=try JSONSerialization.data(withJSONObject:raw)
        let offer=RepairOffer(id:idea,digest:bytes.digest,stage:"review")
        let changed=RepairOffer(id:idea,digest:Data("different".utf8).digest,stage:"review")
        func project(_ scope:String,_ revision:Int)->Workspace {
            Workspace(scope:scope,head:.init(revision:revision,digest:bytes.digest),
                      manifest:.init(v:1,revision:revision,parent:"",files:[]))
        }
        let base=project(scope,1)
        func owner(_ receipt:DesktopDevice.Receipt?=nil,peer:String?=nil,_ proposal:RepairOffer?=nil)->DesktopDevice {
            var value=DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Lab",session:peer ?? session,
                                    online:true,age:1,last:receipt)
            value.repairs=[proposal ?? offer]
            return value
        }
        var run=DesktopActivity.Run(id:idea,title:"Lamp",gate:"approved",updated:1,revision:nil,review:nil,
            tasks:[.init(id:"light",title:"Lighting",role:"unity-systems",status:"done",deps:[],summary:"Done",attempts:1,retries:0)],
            mergeState:"merge blocked")
        run.controlRevision=String(repeating:"c",count:64)
        func view(_ run:DesktopActivity.Run)->ReviewIndex {
            ReviewIndex(scope:scope,entries:[],cloud:[],desktop:[.init(v:1,feed:feed,items:[run])])
        }
        let review=RepairConfirmation(offer,on:owner(),in:base,index:view(run))!
        precondition(review==RepairConfirmation(offer,on:owner(),in:base,index:view(run)))
        precondition(review != RepairConfirmation(offer,on:owner(),in:project(scope,2),index:view(run)))
        precondition(review != RepairConfirmation(offer,on:owner(peer:feed),in:base,index:view(run)))
        precondition(review != RepairConfirmation(offer,on:owner(),in:base,index:nil))
        run.controlRevision=String(repeating:"d",count:64)
        precondition(review != RepairConfirmation(offer,on:owner(),in:base,index:view(run)))
        run.manualPause=true
        precondition(RepairConfirmation(offer,on:owner(),in:base,index:view(run))==nil)
        print("PASS • repair confirmation binds the loaded workflow revision, workspace head, pause state and Mac session")
        var sent=[String]()
        var immediate:String?
        let api=Transport(profile:profile,token:"fixture") { req in
            if req.httpMethod=="GET" {
                precondition(req.url!.lastPathComponent==offer.digest)
                return (bytes,HTTPURLResponse(url:req.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            let body=try JSONDecoder().decode([String:String].self,from:req.httpBody!)
            let ticket=body["id"]!
            precondition(body==["op":"repair-apply","session":session,"id":ticket,"idea":idea,"digest":offer.digest])
            precondition(!sent.contains(ticket))
            sent.append(ticket)
            if let immediate {
                let data=try JSONSerialization.data(withJSONObject:["id":ticket,"op":"repair-apply","state":immediate])
                return (data,HTTPURLResponse(url:req.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            throw URLError(.networkConnectionLost)
        }
        @MainActor func make()->Studio {
            let app=Studio()
            app.testTransport=api
            app.testRepairDefaults=UserDefaults(suiteName:suite)!
            app.space=base;app.devices=[owner()]
            return app
        }
        do {
            let app=make(),host=owner()
            let visit=app.desktopReviewVisit
            precondition(app.reviewHost(host,base:base,visit:visit) != nil)
            app.deviceError=true
            precondition(app.reviewHost(host,base:base,visit:visit)==nil)
            app.deviceError=false
            app.devices=[owner(peer:UUID().uuidString.lowercased())]
            precondition(app.reviewHost(host,base:base,visit:visit)==nil)
            app.devices=[host,host]
            precondition(app.reviewHost(host,base:base,visit:visit)==nil)
            app.devices=[host];app.space=project(scope,2)
            precondition(app.reviewHost(host,base:base,visit:visit)==nil)
            app.space=nil;app.space=base;app.devices=[host]
            precondition(app.reviewHost(host,base:base,visit:visit)==nil)
            precondition(app.reviewHost(host,base:base,visit:app.desktopReviewVisit) != nil)
            print("PASS • approval rejects workspace round trips, changed checkpoints and replaced or ambiguous desktops")
        }
        @MainActor func dispatch(_ app:Studio) {
            let device=app.devices[0]
            app.sendRepair("repair-apply",offer:offer,owner:device,target:device,base:base)
        }
        @MainActor func settled(_ app:Studio) async throws {
            for _ in 0..<150 where app.repairRequests[key]?.pending==true {try await Task.sleep(for:.milliseconds(10))}
            precondition(app.repairRequests[key]?.pending != true)
        }

        let app=make()
        let initial=app.repairDecision(offer,feed:feed,scope:scope)
        dispatch(app) // An unverified diff cannot issue an Apply.
        try await settled(app)
        precondition(sent.isEmpty && !initial.pending(on:nil))
        _=try await app.repairDetail(offer,feed:feed,scope:scope,session:session)
        for state in 0...3 {
            app.devices=[owner()];app.space=base
            dispatch(app)
            // Change the live owner immediately, before the queued Task resumes.
            switch state {
            case 0:app.devices=[owner(peer:UUID().uuidString.lowercased())]
            case 1:app.devices=[owner(nil,peer:session,changed)]
            case 2:app.space=project(scope,2)
            default:app.space=project(String(repeating:"f",count:40),1)
            }
            try await Task.sleep(for:.milliseconds(10))
            try await settled(app)
            precondition(sent.isEmpty && !initial.pending(on:nil))
        }
        print("PASS • repair Apply checks the reviewed bytes, current session, offer and exact project before dispatch")
        let first=make()
        _=try await first.repairDetail(offer,feed:feed,scope:scope,session:session)
        dispatch(first);dispatch(first)
        try await settled(first)
        precondition(sent.count==1 && initial.pending(on:nil))
        first.suspendDesktops()
        let reopened=make()
        _=try await reopened.repairDetail(offer,feed:feed,scope:scope,session:session)
        let identity=reopened.repairDecision(offer,feed:feed,scope:scope)
        func response(_ state:String,_ operation:String="repair-apply",_ index:Int=0)->DesktopDevice.Receipt {
            .init(id:sent[index],op:operation,state:state)
        }
        for result in [nil,response("failed"),response("expired"),response("started"),response("queued"),
                       response("stale","merge"),response("stale","repair-plan")] {
            reopened.devices=[owner(result)]
            dispatch(reopened)
            precondition(identity.pending(on:reopened.devices[0]) && reopened.repairRequests[key]==nil)
        }
        precondition(sent.count==1 && !reopened.repairDecision(changed,feed:feed,scope:scope).pending(on:nil))
        precondition(!reopened.repairDecision(offer,feed:feed,scope:String(repeating:"e",count:40)).pending(on:nil))
        precondition(!reopened.repairDecision(offer,feed:session,scope:scope).pending(on:nil))
        var otherAccount=identity;otherAccount.account=Data("other".utf8).digest
        precondition(!otherAccount.pending(on:nil))
        let saved=defaults.persistentDomain(forName:suite)!
        precondition(saved.count==1 && saved.values.first as? String==sent[0]+"/repair-apply")
        reopened.devices=[owner(response("stale"))]
        precondition(!identity.pending(on:reopened.devices[0]) && sent.count==1)
        dispatch(reopened) // Explicit new user action only after exact stale refusal.
        try await settled(reopened)
        precondition(sent.count==2 && identity.pending(on:reopened.devices[0]))
        identity.rejectedRepair(response("stale"))
        identity.rejectedRepair(response("failed","repair-apply",1))
        precondition(identity.pending(on:nil))
        identity.rejectedRepair(response("stale","repair-apply",1))
        precondition(!identity.pending(on:nil))
        print("PASS • lost Apply acknowledgement, restarts, denial, competing tickets and exact stale recovery")
        for terminal in ["stale","expired"] {
            immediate=terminal
            reopened.devices=[owner()]
            dispatch(reopened)
            try await settled(reopened)
            let request=reopened.repairRequests[key]!
            precondition(request.receipt?.state==terminal && request.error==request.receipt?.message)
            precondition(identity.pending(on:nil)==(terminal=="expired"))
        }
        precondition(sent.count==4)
        print("PASS • an immediate rejection stops polling, expiry preserves the original Apply ticket")
    }
    @MainActor static func main() async throws {
        let dir=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:true)
        defer { try? FileManager.default.removeItem(at:dir) }
        let journal=Journal(file:dir.appendingPathComponent("journal"))
        let p=try Profile(api:"https://mags-test.example.workers.dev",origin:"https://test.auth.us-east-1.amazoncognito.com",clientId:"abcde123",commit:String(repeating:"a",count:40)).checked()
        try await livePresence(p)
        try await liveRefresh(p)
        try await networkReturn(p)
        try await observationWindow(p)
        try await pushRoutes()
        let provider=Profile(api:"https://mags-private-staging.2521andy.workers.dev",origin:p.origin,clientId:p.clientId,commit:p.commit)
        let device=UUID().uuidString.lowercased(),scope=try Workspace.scope(for:"notifications")
        let token=String(repeating:"af",count:32)
        let notifier=Transport(profile:provider,token:"fixture") { req in
            let url=req.url!
            precondition(req.httpMethod=="POST" && url.path=="/v1/projects/staging/notifications/"+scope)
            precondition(req.value(forHTTPHeaderField:"Authorization")=="Bearer fixture" && !url.absoluteString.contains(token))
            let fields=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
            precondition(fields["device"] as? String==device)
            if fields["op"] as? String=="register" {
                precondition(fields["token"] as? String==token && fields["sound"] as? Bool==false && fields["reviews"] as? Bool==true)
            }else {precondition(fields.count==2)}
            return (Data(#"{"state":"on"}"#.utf8),HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        for op in ["register","status","test","disable"] {
            let state=try await notifier.notificationSettings(scope:scope,device:device,op:op,token:token,sound:false)
            precondition(state=="on")
        }
        do{
            _=try await Transport(profile:p,token:"fixture"){_ in fatalError("Untrusted push origin")}.notificationSettings(scope:scope,device:device,op:"register",token:token)
            fatalError("Accepted unrelated service")
        }catch Issue.invalid{}
        print("PASS • notification scope, authorization, preference encoding and token isolation")
        try await repairProgress(p)
        try await desktopControlRecovery(journal)
        try await lostRepair(p)
        try await reviewBoard(p)
        try await activityPolling(p)
        try await syncPreferences(p)
        try await workspaceSwitching(p,dir)
        try await cloudTools(p)
        try await inputFiles(p,dir)
        try await foreground(p,dir)
        try await offlineReview(p,dir)
        try await staleDecisionQueue(p,dir)
        try await offlineNotes(p,dir)
        let old=Data("Desktop draft".utf8)
        let file=Entry(path:"Docs/level.md",blob:.init(h:old.digest,size:old.count,parts:[old.digest]))
        let first=try JSONEncoder().encode(Manifest(v:1,revision:1,parent:"",files:[file]))
        var pointer=Pointer(revision:1,digest:first.digest)
        var objects=[first.digest:first,old.digest:old]
        let job=Job(id:"level",state:"queued",commit:p.commit,input:old.digest,revision:1,index:0,plan:["level.preview","review"],outputs:[])
        let snap=try Snapshot().applying([Event(seq:1,type:"submit",job:job)])
        let held=try Draft.preview(commit:p.commit,width:48,height:32,seed:42,dress:false,kind:.graybox)
        let cancel=try Draft.decision(job,approve:false,displayed:nil)
        try journal.save(snap.enqueue(held).enqueue(cancel))
        let studio=try Studio(journal:journal,workspaceName:"playtest")
        var writes=0,reads=0,decisions=0,heads=0
        let api=Transport(profile:p,token:"fixture") { req in
            let url=req.url!
            var status=200,data=Data()
            if url.path.contains("/commands") {
                let sent=try JSONDecoder().decode(Command.self,from:req.httpBody!)
                precondition(sent.id==cancel.id)
                decisions+=1
                status=409
            } else if url.path.contains("/events") {
                data=Data("[]".utf8)
            } else if url.path.contains("/files/") {
                if req.httpMethod=="PUT" {
                    writes+=1
                    let body=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
                    if body["expected"] as? Int == pointer.revision && body["parent"] as? String == pointer.digest {
                        pointer=Pointer(revision:pointer.revision+1,digest:body["digest"] as! String)
                        throw URLError(.networkConnectionLost)
                    }
                    status=409
                } else {
                    heads+=1
                    data=try JSONEncoder().encode(pointer)
                }
            } else if req.httpMethod=="PUT" {
                let bytes=req.httpBody!
                objects[bytes.digest]=bytes
                data=try JSONEncoder().encode(["digest":bytes.digest])
            } else {
                reads+=1
                data=objects[url.lastPathComponent]!
            }
            return (data,HTTPURLResponse(url:url,statusCode:status,httpVersion:nil,headerFields:nil)!)
        }
        // A conflicting command stays in its durable queue. File updates still flow.
        for _ in 0..<100 {
            do { try await studio.exchange(api);fatalError("Missed conflict") } catch Issue.conflict {}
        }
        precondition(studio.conflict && decisions==1 && reads==1 && heads==100)
        let saved=try journal.load()
        precondition(saved.outbox.map(\.id)==[held.id,cancel.id] && studio.conflictID==cancel.id)
        guard let space=studio.space else { fatalError("Missing checkpoint") }
        let change="Rehearse jump on platform B"
        let updated=try await api.saveNote(change,entry:file,in:space)
        precondition(updated.head==pointer && pointer.revision==2 && writes==1)
        // Simulate loss of both the response and the application's previous state.
        let replay=try await api.saveNote(change,entry:file,in:space)
        precondition(replay.head==updated.head && pointer.revision==2)
        do { _=try await api.saveNote("Overwrite",entry:file,in:space);fatalError() } catch Issue.conflict {}
        do { try await studio.exchange(api);fatalError() } catch Issue.conflict {}
        precondition(studio.space?.head==updated.head && reads==2 && decisions==1)
        let text=try await api.contents(studio.space!.visible[0],in:studio.space!)
        precondition(text==Data(change.utf8))
        pointer=space.head
        do { try await studio.exchange(api);fatalError() } catch Issue.invalid {}
        pointer=Pointer(revision:2,digest:old.digest)
        do { try await studio.exchange(api);fatalError() } catch Issue.invalid {}
        precondition(studio.space?.head==updated.head)
        print("PASS • 100 polls, one manifest download, stale decision isolation, lost note acknowledgement, replay and rollback checks")
    }
}

extension Reconnect {
    @MainActor static func workspaceSwitching(_ profile:Profile,_ dir:URL) async throws {
        let journal=Journal(file:dir.appendingPathComponent(UUID().uuidString))
        let a="first", b="second"
        let scopeA=try Workspace.scope(for:a), scopeB=try Workspace.scope(for:b)
        let manifest=try JSONEncoder().encode(Manifest(v:1,revision:1,parent:"",files:[]))
        let head=Pointer(revision:1,digest:manifest.digest)
        let original=Workspace(scope:scopeA,head:head,manifest:try JSONDecoder().decode(Manifest.self,from:manifest))
        let item=try ProjectTool(role:"studio",tool:"codex").draft(input:"Check files",space:original,commit:profile.commit)
        try journal.save(Snapshot().enqueue(item))
        let app=try Studio(journal:journal,workspaceName:a)
        app.profile=profile
        app.paired=true
        app.space=original
        let draft=try WorkspaceNote(path:"Docs/Plan.md",original:manifest.digest,text:"First workspace",queued:true)
        try app.keep(draft,replacing:nil)
        let recentKey="MAGS.recentWorkspaces."+journal.file.lastPathComponent
        let defaults=UserDefaults.standard
        let saved=defaults.object(forKey:profile.namespace)
        defer {
            defaults.removeObject(forKey:recentKey)
            defaults.set(saved,forKey:profile.namespace)
        }
        var offline=false
        app.testTransport=Transport(profile:profile,token:"fixture") { req in
            if offline { throw URLError(.notConnectedToInternet) }
            let url=req.url!
            precondition(req.httpMethod=="GET")
            let data:Data
            if url.path.hasSuffix("/events") { data=Data("[]".utf8) }
            else if url.path.contains("/files/") {
                let exists=[scopeA,scopeB].contains(url.lastPathComponent)
                data=try JSONEncoder().encode(exists ? head : Pointer(revision:0,digest:""))
            } else {
                precondition(url.lastPathComponent==manifest.digest)
                data=manifest
            }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        do { try await app.switchWorkspace(to:"missing"); fatalError() } catch Issue.noCheckpoint {}
        offline=true
        do { try await app.switchWorkspace(to:b); fatalError() } catch {}
        precondition(app.workspaceName==a && app.space?.scope==scopeA && app.notes==[draft])
        offline=false
        try await app.switchWorkspace(to:b)
        precondition(app.paired && app.workspaceName==b && app.space?.scope==scopeB && app.notes.isEmpty)
        precondition(app.recentWorkspaces==[a] && defaults.string(forKey:profile.namespace)==b)
        let pending=try journal.load().outbox
        precondition(pending.count==1 && pending[0].id==item.id && pending[0].payload==item.payload)
        let payload=try JSONSerialization.jsonObject(with:pending[0].payload!) as! [String:Any]
        precondition(payload["scope"] as? String==scopeA)
        do { _ = try await app.write(in:original) { _ in fatalError() }; fatalError() } catch Issue.account {}
        let otherDraft=try WorkspaceNote(path:draft.path,original:draft.original,text:"Second workspace",queued:false)
        try app.keep(otherDraft,replacing:nil)
        try await app.switchWorkspace(to:a)
        precondition(app.notes==[draft] && app.recentWorkspaces==[b])
        try await app.switchWorkspace(to:b)
        precondition(app.notes==[otherDraft] && app.recentWorkspaces==[a])
        print("PASS • signed-in switching, failed lookup, offline recovery, remembered selection, isolated drafts and queued task target")
    }

    @MainActor static func foreground(_ p:Profile,_ dir:URL) async throws {
        let app=try Studio(journal:Journal(file:dir.appendingPathComponent("resume")),workspaceName:"resume")
        app.paired=true
        defer { app.monitor(false);app.testTransport=nil }
        var hold:CheckedContinuation<Void,Never>?
        var polls=0
        @MainActor func reply(_ request:URLRequest) async throws -> (Data,URLResponse) {
            let url=request.url!
            let data:Data
            if url.path.contains("/events") {
                polls+=1
                if polls==1 { await withCheckedContinuation { hold=$0 } }
                data=Data("[]".utf8)
            } else {
                precondition(url.path.contains("/files/") && request.httpMethod=="GET")
                data=try JSONEncoder().encode(Pointer(revision:0,digest:""))
            }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        app.testTransport=Transport(profile:p,token:"fixture") { try await reply($0) }
        app.monitor(true)
        for _ in 0..<200 where hold==nil { try await Task.sleep(for:.milliseconds(10)) }
        guard let release=hold else { fatalError("First poll did not start") }
        for _ in 0..<3 { app.monitor(false);app.monitor(true) }
        try await Task.sleep(for:.milliseconds(50))
        precondition(polls==1 && app.syncing)
        release.resume()
        for _ in 0..<200 where app.last==nil { try await Task.sleep(for:.milliseconds(10)) }
        precondition(polls==2 && app.last != nil && !app.syncing && app.space?.head.revision==0)
        print("PASS • rapid foreground changes coalesce into one immediate refresh after a late response")
    }

    @MainActor static func offlineReview(_ p:Profile,_ dir:URL) async throws {
        let journal=Journal(file:dir.appendingPathComponent("review.json"))
        let store=SavedResults(journal:journal)
        let layout=Data("fixture layout".utf8),result=Data("fixture dressing".utf8)
        let hash=result.digest
        try store.pin(result,as:hash)
        let isolated=SavedResults(journal:Journal(file:dir.appendingPathComponent("other.json")))
        let other=try isolated.read(hash)
        precondition(other==nil)
        do { try store.pin(layout,as:hash);fatalError() } catch Issue.invalid {}
        let local=journal.file.appendingPathExtension("results").appendingPathComponent(hash)
        try layout.write(to:local)
        do { _=try store.read(hash);fatalError() } catch Issue.invalid {}
        try store.pin(result,as:hash)
        for i in 1...7 {
            let data=Data([UInt8(i)])
            try store.pin(data,as:data.digest)
        }
        do { try store.pin(layout,as:layout.digest);fatalError() } catch Issue.full {}
        try store.pin(result,as:hash)
        let review=Job(id:"fixture",state:"review",commit:p.commit,input:Data("input".utf8).digest,revision:5,index:2,
                       plan:["level.preview","dressing.preview","review"],outputs:[layout.digest,hash])
        precondition(review.artifacts==[hash,layout.digest,review.input])
        let initial=Snapshot(cursor:5,jobs:[review.id:review],recent:[review.id])
        try journal.save(initial)
        let restored=try Studio(journal:journal,workspaceName:"playtest")
        guard let bytes=try restored.savedResults?.read(hash) else { fatalError() }
        let draft=try Draft.decision(review,approve:true,displayed:bytes.digest)
        try journal.save(restored.snapshot.enqueue(draft))
        let done=Job(id:review.id,state:"done",commit:p.commit,input:review.input,revision:6,index:3,
                     plan:review.plan,outputs:review.outputs)
        let receipt=Event(seq:6,type:"approve",job:done)
        var posts=[String](),applied=Set<String>()
        let api=Transport(profile:p,token:"fixture") { req in
            let url=req.url!
            let data:Data
            if url.path.hasSuffix("/commands") {
                let command=try JSONDecoder().decode(Command.self,from:req.httpBody!)
                precondition(command.type=="approve" && command.revision==5 && command.artifact==hash)
                posts.append(command.id)
                if applied.insert(command.id).inserted { throw Issue.lost }
                data=try JSONEncoder().encode(receipt)
            } else if url.path.hasSuffix("/events") {
                let feed = !applied.isEmpty && url.query=="after=5" ? [receipt] : []
                data=try JSONEncoder().encode(feed)
            } else {
                precondition(url.path.contains("/files/") && req.httpMethod=="GET")
                data=try JSONEncoder().encode(Pointer(revision:0,digest:""))
            }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let first=try Studio(journal:journal,workspaceName:"playtest")
        do { try await first.exchange(api);fatalError() } catch Issue.lost {}
        let retry=try Studio(journal:journal,workspaceName:"playtest")
        precondition(retry.snapshot.outbox.first?.id==draft.id)
        try await retry.exchange(api)
        try await retry.exchange(api)
        let finalState=try journal.load()
        precondition(posts==[draft.id,draft.id] && applied.count==1)
        precondition(finalState.outbox.isEmpty && finalState.cursor==6 && finalState.jobs[review.id]==done)
        try store.clear()
        let removed=try store.read(hash)
        precondition(removed==nil)
        print("PASS • protected result isolation, corruption, capacity, approval restart and one simulated application")
    }
}

extension Reconnect {
    @MainActor static func offlineNotes(_ p:Profile,_ dir:URL) async throws {
        let journal=Journal(file:dir.appendingPathComponent("notes.json"))
        func open(_ name:String="island") throws -> Studio {
            try Studio(journal:journal,workspaceName:name)
        }
        let initial=Data("Start".utf8)
        let a="Docs/layout.md",b="Design/art.txt",c="Docs/sound.md"
        func entry(_ path:String,_ data:Data)->Entry {
            Entry(path:path,blob:.init(h:data.digest,size:data.count,parts:[data.digest]))
        }
        var objects=[initial.digest:initial]
        var head=Pointer(revision:0,digest:"")
        func desktop(_ files:[Entry]) throws {
            let raw=try JSONEncoder().encode(Manifest(v:1,revision:head.revision+1,parent:head.digest,files:files))
            objects[raw.digest]=raw
            head=Pointer(revision:head.revision+1,digest:raw.digest)
        }
        let first=try open()
        let local=try WorkspaceNote(path:a,original:initial.digest,text:"Phone",queued:false)
        try first.keep(local,replacing:nil)
        let reopened=try open(),other=try open("other")
        let account=try Studio(journal:Journal(file:dir.appendingPathComponent("other-account")),workspaceName:"island")
        precondition(reopened.notes==[local] && other.notes.isEmpty && account.notes.isEmpty)
        let queued=try WorkspaceNote(path:a,original:initial.digest,text:local.text,queued:true)
        try reopened.keep(queued,replacing:local)
        do { try reopened.keep(local,replacing:local);fatalError("Old edit replaced a new one") } catch Issue.stale {}
        do { try reopened.discard(local);fatalError("Stale discard") } catch Issue.stale {}
        let second=try WorkspaceNote(path:b,original:initial.digest,text:"Color",queued:true)
        let retained=try WorkspaceNote(path:c,original:initial.digest,text:"Music",queued:false)
        try reopened.keep(second,replacing:nil)
        try reopened.keep(retained,replacing:nil)
        let original=Data("Desktop".utf8)
        objects[original.digest]=original
        try desktop([entry(a,original),entry(b,initial),entry(c,initial)])
        var offline=false,writes=0
        let api=Transport(profile:p,token:"fixture") { req in
            if offline { throw Issue.lost }
            let url=req.url!
            var data=Data()
            if url.path.contains("/events") { data=Data("[]".utf8) }
            else if url.path.contains("/files/") {
                if req.httpMethod=="PUT" {
                    let body=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
                    precondition(body["expected"] as? Int==head.revision && body["parent"] as? String==head.digest)
                    head=Pointer(revision:head.revision+1,digest:body["digest"] as! String)
                    writes+=1
                    if writes==1 {
                        // Both the reply and the verification read are lost.
                        offline=true
                        throw Issue.lost
                    }
                }
                data=try JSONEncoder().encode(head)
            } else if req.httpMethod=="PUT" {
                let raw=req.httpBody!
                objects[raw.digest]=raw
                data=try JSONEncoder().encode(["digest":raw.digest])
            } else { data=objects[url.lastPathComponent]! }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let device=try open()
        do { try await device.exchange(api);fatalError() } catch Issue.lost {}
        precondition(device.notes.count==3 && device.sendingNote==nil && !device.busy)
        precondition(objects[Data("Phone".utf8).digest]==nil && objects[Data("Music".utf8).digest]==nil)
        offline=false
        let restored=try open()
        try await restored.exchange(api)
        precondition(restored.notes==[queued,retained] && writes==1 && head.revision==2)
        precondition(queued.conflicts(with:restored.space))
        let merged=try WorkspaceNote(path:a,original:original.digest,text:"Desktop + Phone",queued:true)
        try restored.keep(merged,replacing:queued)
        try await restored.exchange(api)
        precondition(writes==2 && head.revision==3 && restored.notes==[retained])
        let files=restored.space!.visible
        precondition(files[0].blob?.h==Data(merged.text.utf8).digest && files[1].blob?.h==Data(second.text.utf8).digest)
        // Deletion must not be mistaken for a file with empty text.
        try desktop(Array(files.prefix(2)))
        let empty=try WorkspaceNote(path:c,original:initial.digest,text:"",queued:true)
        try restored.keep(empty,replacing:retained)
        try await restored.exchange(api)
        precondition(restored.notes==[empty] && empty.conflicts(with:restored.space) && writes==2)
        try restored.discard(empty)
        let cleared=try open()
        precondition(cleared.notes.isEmpty)
        for path in ["Assets/scene.md","Docs/../x.txt","Docs/.hidden.md","Design/a.cs"] {
            do { _=try WorkspaceNote(path:path,original:original.digest,text:"",queued:true);fatalError() } catch Issue.invalid {}
        }
        do { try WorkspaceNote.validate(String(repeating:"é",count:131073));fatalError() } catch Issue.oversized {}
        do { try WorkspaceNote.validate("api_key=fixture");fatalError() } catch Issue.invalid {}
        let suffix=String(repeating:"a",count:24),checkout="unity-systems-task-"+suffix
        try WorkspaceNote.validate("Verified (worktrees/"+checkout+"), `"+checkout+".lock`.")
        for invalid in ["sk-"+suffix,checkout+".suffix",checkout+" sk-"+suffix,checkout+".lock api_key=fixture"] {
            do {try WorkspaceNote.validate(invalid);fatalError()} catch Issue.invalid {}
        }
        for i in 0..<8 {
            try cleared.keep(WorkspaceNote(path:"Docs/\(i).md",original:original.digest,text:"",queued:false),replacing:nil)
        }
        do { try cleared.keep(local,replacing:nil);fatalError() } catch Issue.notesFull {}
        print("PASS • offline drafts, account and workspace isolation, restart after lost receipt, conflict merge, deletion and capacity")
    }
}

extension Reconnect {
    static func cloudTools(_ p:Profile) async throws {
        var config=try JSONSerialization.jsonObject(with:JSONEncoder().encode(p)) as! [String:Any]
        config["workspace"]="shared"
        config["mobileClientId"]="phone12345"
        let (mobile,name)=try Profile.pairing(JSONSerialization.data(withJSONObject:config))
        precondition(mobile.clientId=="phone12345" && name=="shared")
        config["mobileClientId"]=p.clientId
        do { _=try Profile.pairing(JSONSerialization.data(withJSONObject:config));fatalError() } catch Issue.desktopProfile {}
        var head=Pointer(revision:0,digest:"")
        var objects=[String:Data]()
        var writes=0
        let api=Transport(profile:mobile,token:"fixture") { req in
            let url=req.url!
            let data:Data
            if url.path.hasSuffix("/events") { data=Data("[]".utf8) }
            else if url.path.hasSuffix("/generate") {
                precondition(req.httpMethod=="POST")
                data=Data("using UnityEngine;\npublic class MagsSpin : MonoBehaviour {}".utf8)
            } else if url.path.contains("/files/") {
                if req.httpMethod=="PUT" {
                    let body=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
                    precondition(body["expected"] as? Int == head.revision && body["parent"] as? String == head.digest)
                    writes+=1
                    head=Pointer(revision:head.revision+1,digest:body["digest"] as! String)
                }
                data=try JSONEncoder().encode(head)
            } else if req.httpMethod=="PUT" {
                let body=req.httpBody!
                objects[body.digest]=body
                data=try JSONEncoder().encode(["digest":body.digest])
            } else { data=objects[url.lastPathComponent]! }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        do { _=try await api.checkConnection("shared");fatalError() } catch Issue.noCheckpoint {}
        do { try await api.phoneCheck(code:"shared");fatalError() } catch Issue.invalid {}
        precondition(writes==0)
        let request=try await api.checkConnection("shared",create:true)
        let codex=ProjectTool(role:"studio",tool:"codex")
        let task=try codex.draft(input:"Review the project",space:request,commit:p.commit)
        precondition(task.command.plan==["project.run"] && mobile.permits(task))
        let body=try JSONSerialization.jsonObject(with:task.payload!) as! [String:Any]
        precondition(body["digest"] as? String == request.head.digest && body["scope"] as? String == request.scope)
        do { _=try await api.checkConnection("shared",create:true);fatalError() } catch Issue.conflict {}
        let checked=try await api.checkConnection("shared")
        precondition(checked.head==request.head && writes==1)
        let code=try await api.generate(.spin,value:90)
        let next=try await api.addAsset(.spin,data:code,in:checked)
        precondition(next.visible.contains { $0.path.hasSuffix(".cs.txt") })
        // Keep the original manifest digest while the object store returns
        // different bytes. A retry must neither claim success nor republish.
        objects[code.digest]=Data("damaged".utf8)
        do {
            _=try await api.addAsset(.spin,data:code,in:next)
            fatalError("Damaged draft accepted on replay")
        } catch Issue.invalid {}
        objects[code.digest]=code
        let verified=try await api.addAsset(.spin,data:code,in:next)
        precondition(verified.head==next.head && writes==2)
        print("PASS • duplicate save checks stored bytes without publishing again")
        do { _=try await api.addAsset(.sprite,data:code,in:next);fatalError() } catch Issue.invalid {}
        do { _=try codex.draft(input:"password = hidden",space:next,commit:p.commit);fatalError() } catch Issue.invalid {}
        let fbx=Data("Kaydara FBX Binary  ".utf8)+Data([0,26,0])+Data(repeating:0,count:60)
        let job=Job(id:"block",state:"done",commit:p.commit,input:code.digest,revision:4,index:2,plan:["mesh.block","review"],outputs:[fbx.digest])
        do { _=try await api.addBlock(fbx+Data([1]),job:job,in:next);fatalError() } catch Issue.invalid {}
        let saved=try await api.addBlock(fbx,job:job,in:next)
        precondition(saved.visible.count==3 && writes==3)
        print("PASS • read-only verification, mobile identity, cloud workspace and pinned job, code draft and FBX integrity")
    }
}

extension Reconnect {
    @MainActor static func inputFiles(_ p:Profile,_ dir:URL) async throws {
        let scope=try Workspace.scope(for:"upload-test")
        let base=Manifest(v:1,revision:1,parent:"",files:[])
        let first=Pointer(revision:1,digest:try JSONEncoder().encode(base).digest)
        let space=Workspace(scope:scope,head:first,manifest:base)
        var remote=first,updates=0
        var blocks=[String:Data]()
        let client=Transport(profile:p,token:"fixture") { req in
            let url=req.url!
            var status=200,data=Data()
            if url.path.contains("/objects/") {
                let bytes=req.httpBody!
                precondition(req.httpMethod=="PUT" && bytes.digest==url.lastPathComponent && bytes.count<=4194304)
                blocks[bytes.digest]=bytes
                data=try JSONEncoder().encode(["digest":bytes.digest])
            } else {
                precondition(url.path.hasSuffix("/files/"+scope))
                if req.httpMethod=="PUT" {
                    let change=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
                    let hash=change["digest"] as! String
                    if change["parent"] as? String==remote.digest && change["expected"] as? Int==remote.revision {
                        let doc=try JSONDecoder().decode(Manifest.self,from:blocks[hash]!)
                        precondition(doc.parent==remote.digest && doc.revision==remote.revision+1)
                        remote=Pointer(revision:doc.revision,digest:hash)
                        updates+=1
                    } else {status=409}
                }
                data=try JSONEncoder().encode(remote)
            }
            return (data,HTTPURLResponse(url:url,statusCode:status,httpVersion:nil,headerFields:nil)!)
        }
        let fragment=UUID().uuidString.lowercased()
        let clip="_Staging/cloud/inputs/"+fragment+"/Clip.mp4"
        let sprite="Assets/_Project/Imports/"+fragment+"/Icon.png"
        let movie=dir.appendingPathComponent("clip"),image=dir.appendingPathComponent("icon")
        let source=Data(repeating:60,count:4200005)
        try source.write(to:movie)
        try Data([1,2,3]).write(to:image)
        let batch=[clip:movie,sprite:image]
        let saved=try await client.addToolInputs(batch,in:space)
        precondition(saved.visible.map(\.path)==[sprite,clip] && saved.head==remote && updates==1)
        let blob=saved.visible.last!.blob!
        precondition(blob.h==source.digest && blob.parts.count==2 && blocks[blob.parts[0]]!+blocks[blob.parts[1]]! == source)
        let replay=try await client.addToolInputs(batch,in:saved)
        precondition(replay.head==saved.head && updates==1)
        do {_=try await client.addToolInputs([clip:image],in:saved);fatalError("Overwrote a prior upload")} catch Issue.conflict {}
        do {_=try await client.addToolInputs([clip:movie,clip.lowercased():image],in:space);fatalError("Case collision")} catch Issue.conflict {}
        do {_=try await client.addToolInputs(["../Clip.mp4":movie],in:saved);fatalError("Invalid path accepted")} catch Issue.invalid {}
        remote=Pointer(revision:3,digest:String(repeating:"e",count:64))
        do {_=try await client.addToolInputs([clip+"x":movie],in:saved);fatalError("Overwrote desktop edit")} catch Issue.conflict {}
        precondition(updates==1 && remote.revision==3)
        remote=saved.head
        let before=blocks.count
        let revised=try await client.publishLibraryItem(source:saved.visible[0],url:nil,name:"Fresh icon",kind:"sprite",license:"Studio owned",credit:"A",tags:"fresh,ui",in:saved)
        precondition(updates==2 && revised.visible.count==4 && blocks.count==before+2)
        let entry=WorkspaceLibraryItem.candidates(revised).first!
        let bytes=blocks[entry.blob!.h]!
        let good=try WorkspaceLibraryItem.parse(bytes,entry:entry,in:revised)
        precondition(good.current(in:revised) && !good.current(in:saved) && good.role=="2d-ui-design" && good.tags==["fresh","ui"])
        let task=try good.task(in:revised,commit:p.commit)
        let command=try JSONSerialization.jsonObject(with:task.payload!) as! [String:Any]
        precondition(command["tool"] as? String=="shared_library_import" && command["scope"] as? String==revised.scope)
        do {_=try WorkspaceLibraryItem.parse(bytes+Data([0]),entry:entry,in:revised);fatalError("Accepted tampered asset metadata")} catch Issue.invalid {}
        var bad=revised.manifest
        let i=bad.files.firstIndex(where:{$0.path==good.files.first!.path})!
        bad.files[i].blob=blob
        let changed=Workspace(scope:scope,head:revised.head,manifest:bad)
        do {_=try WorkspaceLibraryItem.parse(bytes,entry:entry,in:changed);fatalError("Accepted an edited asset")} catch Issue.invalid {}
        do {_=try good.task(in:changed,commit:p.commit);fatalError("Submitted an outdated library request")} catch Issue.stale {}
        do {_=try await client.publishLibraryItem(source:saved.visible[0],url:nil,name:"Duplicate",kind:"sprite",license:"Studio",credit:"",tags:"",in:revised);fatalError("Duplicated a shared asset")} catch Issue.conflict {}
        let audio=dir.appendingPathComponent("Chime.wav")
        try source.write(to:audio)
        let uploaded=try await client.publishLibraryItem(source:nil,url:audio,name:"Chime",kind:"audio",license:"Sound license",credit:"Composer",tags:"effect",in:revised)
        let newEntry=WorkspaceLibraryItem.candidates(uploaded).first(where:{$0 != entry})!
        let sound=try WorkspaceLibraryItem.parse(blocks[newEntry.blob!.h]!,entry:newEntry,in:uploaded)
        precondition(sound.files[0].blob==blob && sound.role=="audio-sound" && sound.attribution.contains("Composer"))
        precondition(updates==3 && remote.revision==4)
        do {_=try await client.publishLibraryItem(source:saved.visible[0],url:nil,name:"Different",kind:"ui",license:"Studio",credit:"",tags:"",in:revised);fatalError("Overwrote a remote library change")} catch Issue.conflict {}
        precondition(!WorkspaceLibraryItem.validName("../secret.key") && !WorkspaceLibraryItem.validName("access_token.json"))
        print("PASS • project library source reuse, two-part upload, credits, wrong hashes, duplicates and competing edits")
        print("PASS • batched inputs, verified multi-part attachment, replay, collision and concurrent desktop edit")
    }
    @MainActor static func staleDecisionQueue(_ p:Profile,_ dir:URL) async throws {
        let journal=Journal(file:dir.appendingPathComponent("stale-decisions"))
        let digest=Data("review artifact".utf8).digest
        func job(_ id:String,_ revision:Int,_ state:String="review")->Job {
            Job(id:id,state:state,commit:p.commit,input:digest,revision:revision,index:0,plan:["review"],outputs:[])
        }
        let a=job("stale-A",1), b=job("live-B",1), c=job("stale-C",1), d=job("live-D",1)
        let start=try Snapshot().applying([a,b,c,d].enumerated().map {
            Event(seq:Int64($0.offset+1),type:"submit",job:$0.element)
        })
        let oldApproval=try Draft.decision(a,approve:true,displayed:digest)
        let receiptReplay=try Draft.decision(b,approve:true,displayed:digest)
        let oldCancel=try Draft.decision(c,approve:false,displayed:nil)
        let liveApproval=try Draft.decision(d,approve:true,displayed:digest)
        var pending=start
        for item in [oldApproval,receiptReplay,oldCancel,liveApproval] { pending=try pending.enqueue(item) }
        try journal.save(pending)
        let device=try Studio(journal:journal,workspaceName:"shared")
        var sent:[String]=[]
        // B was already approved remotely but lost its response. Its exact
        // receipt must clear the draft rather than marking the revision stale.
        var feed=[Event(seq:5,type:"review",job:job(a.id,2)),
                  Event(seq:6,type:"approve",job:job(b.id,2,"completed")),
                  Event(seq:7,type:"review",job:job(c.id,2))]
        let api=Transport(profile:p,token:"fixture") { req in
            let url=req.url!
            var code=200
            let data:Data
            if url.path.hasSuffix("/commands") {
                let command=try JSONDecoder().decode(Command.self,from:req.httpBody!)
                sent.append(command.id)
                if command.id==oldApproval.id || command.id==oldCancel.id {
                    code=409
                    data=try JSONEncoder().encode(["error":"refresh before changing a stale job"])
                } else if command.id==receiptReplay.id {
                    data=try JSONEncoder().encode(feed[1])
                } else {
                    precondition(command.id==liveApproval.id)
                    let event=Event(seq:8,type:"approve",job:job(d.id,2,"completed"))
                    feed.append(event)
                    data=try JSONEncoder().encode(event)
                }
            } else if url.path.hasSuffix("/events") {
                let raw=URLComponents(url:url,resolvingAgainstBaseURL:false)?.queryItems?.first?.value
                let cursor=Int64(raw ?? "") ?? 0
                data=try JSONEncoder().encode(feed.filter{$0.seq>cursor})
            } else {
                precondition(url.path.contains("/files/"))
                data=try JSONEncoder().encode(Pointer(revision:0,digest:""))
            }
            return (data,HTTPURLResponse(url:url,statusCode:code,httpVersion:nil,headerFields:nil)!)
        }
        try await device.exchange(api)
        precondition(sent==[oldApproval.id,receiptReplay.id,oldCancel.id,liveApproval.id])
        precondition(!device.conflict && device.snapshot.cursor==8)
        let reopened=try Studio(journal:journal,workspaceName:"shared")
        reopened.profile=p
        precondition(reopened.snapshot.outbox.map(\.id)==[oldApproval.id,oldCancel.id])
        precondition(reopened.snapshot.decisionIsParked(oldApproval.id) && reopened.snapshot.decisionIsParked(oldCancel.id))
        try await reopened.exchange(api)
        precondition(sent.count==4,"A parked decision was retried on restart")
        await reopened.discardRequest(oldApproval)
        precondition(reopened.snapshot.outbox.map(\.id)==[oldCancel.id])
        precondition(!reopened.snapshot.decisionIsParked(oldApproval.id) && reopened.snapshot.decisionIsParked(oldCancel.id))
        let persisted=try journal.load()
        precondition(!persisted.decisionIsParked(oldApproval.id) && persisted.decisionIsParked(oldCancel.id))
        let fresh=try Draft.decision(job(a.id,2),approve:true,displayed:digest)
        _=try reopened.snapshot.enqueue(fresh)
        print("PASS • confirmed stale decisions stay parked across restart, other jobs and duplicate receipts flow")
    }
}

extension Reconnect {
    @MainActor static func networkReturn(_ profile:Profile) async throws {
        let app=Studio(),scope=String(repeating:"a",count:40)
        app.space=Workspace(scope:scope,head:.init(revision:1,digest:String(repeating:"d",count:64)),
                            manifest:Manifest(v:1,revision:1,parent:"",files:[]))
        var board=0,devices=0,status=0
        var held:CheckedContinuation<Void,Never>?
        @MainActor func reply(_ request:URLRequest) async throws -> (Data,URLResponse) {
            let url=request.url!
            let body=try JSONSerialization.jsonObject(with:request.httpBody!) as! [String:Any]
            let value:[String:Any]
            if url.path.contains("/desktop-requests/") {
                precondition(body["op"] as? String=="devices")
                devices+=1
                value=["devices":[]]
            } else {
                precondition(url.path.hasSuffix("/repository/"+scope) && body["action"] as? String=="live")
                board+=1
                let index=board
                if index==3 {await withCheckedContinuation {held=$0}}
                value=["runs":[],"sources":[],"revision":"0","total":0,"hasMore":false,
                       "boardToken":String(repeating:"a",count:64),"observed":index*1000]
            }
            if status==0 {throw URLError(.notConnectedToInternet)}
            return (try JSONSerialization.data(withJSONObject:value),
                    HTTPURLResponse(url:url,statusCode:status,httpVersion:nil,headerFields:nil)!)
        }
        app.testTransport=Transport(profile:profile,token:"fixture") {try await reply($0)}
        await app.pollWorkflows()
        await app.pollDesktops()
        precondition(app.liveDelayed && app.deviceError)
        let epoch=app.networkEpoch
        status=200
        await app.networkRestored()
        precondition(board==2 && devices==2 && !app.liveDelayed && !app.deviceError)
        precondition(app.networkEpoch != epoch && app.liveIndex?.observed==2000)
        let previous=Task {await app.pollWorkflows()}
        for _ in 0..<200 where held==nil {try await Task.sleep(for:.milliseconds(10))}
        guard let stale=held else {fatalError("No pending board read")}
        await app.networkRestored()
        stale.resume()
        await previous.value
        precondition(board==4 && devices==3 && app.liveIndex?.observed==4000)
        status=429
        await app.pollWorkflows()
        await app.pollDesktops()
        status=200
        await app.networkRestored()
        precondition(board==5 && devices==4 && app.liveDelayed && app.deviceError)
        app.space=nil
        await app.networkRestored()
        precondition(board==5 && devices==4)
        print("PASS • network return recovers workflow and device reads, fences late replies and honors rate limits")
    }

    @MainActor static func liveRefresh(_ profile:Profile) async throws {
        let app=Studio(),scope=String(repeating:"a",count:40),wrong=String(repeating:"b",count:40)
        let sample=Workspace(scope:scope,head:.init(revision:1,digest:String(repeating:"d",count:64)),
                             manifest:Manifest(v:1,revision:1,parent:"",files:[]))
        app.space=sample
        let token=String(repeating:"a",count:64),replacement=String(repeating:"b",count:64)
        var calls=0,blocked=false,started=0
        var hold:CheckedContinuation<Void,Never>?
        @MainActor func reply(_ req:URLRequest) async throws -> (Data,URLResponse) {
            let url=req.url!
            precondition(url.path.hasSuffix("/repository/"+scope))
            let body=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
            precondition(body["action"] as? String=="live" && body["after"] as? Int==0)
            calls+=1
            let index=calls
            let value:[String:Any]
            if [1,5,7,9].contains(index) {
                precondition(body["ifBoardToken"]==nil)
                value=["runs":[],"sources":[],"revision":"0","total":0,"hasMore":false,
                       "boardToken":index==1 ? token:replacement,"observed":index*1000]
            } else {
                let expected=index<5 ? token:replacement
                precondition(body["ifBoardToken"] as? String==expected)
                value=["unchanged":true,"boardToken":expected,"scope":scope,"observed":index*1000]
            }
            if blocked {
                blocked=false
                await withCheckedContinuation {hold=$0}
            }
            return (try JSONSerialization.data(withJSONObject:value),HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        app.testTransport=Transport(profile:profile,token:"fixture") {try await reply($0)}
        func waitForHold() async throws -> CheckedContinuation<Void,Never> {
            for _ in 0..<200 where hold==nil {try await Task.sleep(for:.milliseconds(10))}
            guard let value=hold else{fatalError("board request missing")}
            hold=nil
            return value
        }
        precondition(app.workflowCadence(focused:true) == .seconds(20))
        await app.pollWorkflows()
        precondition(calls==1 && app.workflowCadence(focused:true) == .milliseconds(1500))
        precondition(app.workflowCadence(focused:false) == .seconds(15))
        let original=app.activityHint
        await app.receivedActivity(scope:wrong,kind:"macStarted")
        precondition(calls==1 && original==app.activityHint)
        blocked=true
        let reading=Task {await app.pollWorkflows()}
        let release=try await waitForHold()
        let group=(0..<8).map { n in Task {
            started+=1
            if n.isMultiple(of:2) {await app.pollWorkflows()}
            else {await app.receivedActivity(scope:scope,kind:"macStarted")}
        }}
        for _ in 0..<200 where started<8 {try await Task.sleep(for:.milliseconds(10))}
        precondition(started==8 && calls==2)
        release.resume()
        await reading.value
        for pending in group {await pending.value}
        precondition(calls==3 && app.liveIndex?.observed==3000 && original != app.activityHint)
        // A non-cooperative transport can return a stale success after wake.
        blocked=true
        let sleeping=Task {await app.pollWorkflows()}
        let late=try await waitForHold()
        app.suspendDesktops()
        precondition(app.liveIndex==nil && app.liveChecked==nil)
        let waking=Task {await app.monitorWorkflows(focused:true)}
        for _ in 0..<200 where app.liveIndex==nil {try await Task.sleep(for:.milliseconds(10))}
        waking.cancel()
        await waking.value
        late.resume()
        await sleeping.value
        precondition(calls==5 && app.liveIndex?.observed==5000 && !app.liveDelayed)
        // Leave and return to the identical scope while a response is held.
        blocked=true
        let changing=Task {await app.pollWorkflows()}
        let old=try await waitForHold()
        app.space=nil;app.space=sample
        await app.pollWorkflows()
        old.resume()
        await changing.value
        precondition(calls==7 && app.liveIndex?.observed==7000)
        blocked=true
        let signingOut=Task {await app.pollWorkflows()}
        let priorAccount=try await waitForHold()
        app.disconnect()
        priorAccount.resume()
        await signingOut.value
        precondition(calls==8 && app.liveIndex==nil && app.liveChecked==nil && !app.liveDelayed)
        print("PASS • foreground wake, scoped notifications, burst coalescing, late responses, workspace replay and logout")
    }

    @MainActor static func pushRoutes() async throws {
        let id=UUID().uuidString.lowercased(),device=UUID().uuidString.lowercased()
        let scope=try Workspace.scope(for:"notifications"),token=String(repeating:"ab",count:32)
        let project=try Profile.accountProject(id)
        for build in ["development","production"] {
            let environment=build=="development" ? "sandbox":"production"
            var api=Transport(profile:project,token:"fixture") {req in
                let url=req.url!
                precondition(url.absoluteString==Profile.awsAccount.api+"/v1/projects/"+id+"/notifications/"+scope)
                let body=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
                precondition(body["environment"] as? String==environment && body["device"] as? String==device)
                let op=body["op"] as! String
                precondition(op.hasSuffix("-production") == (environment=="production"))
                if op.hasPrefix("register") {precondition(body["token"] as? String==token)}
                else {precondition(body["token"]==nil)}
                let reply=try JSONSerialization.data(withJSONObject:["state":"on","environment":environment])
                return (reply,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            api.signedPushEnvironment=build
            for op in ["register","status","test","disable"] {
                let state=try await api.notificationSettings(scope:scope,device:device,op:op,token:token)
                precondition(state=="on")
            }
        }
        var wrong=project
        wrong.project=UUID().uuidString.lowercased()
        let staging=Profile(api:"https://mags-private-staging.2521andy.workers.dev",origin:project.origin,
                            clientId:project.clientId,commit:project.commit)
        for (route,build) in [(wrong,"development"),(.awsAccount,"development"),(staging,"production"),(project,"unverified"),(project,nil)] as [(Profile,String?)] {
            var api=Transport(profile:route,token:"fixture") {_ in fatalError("Unverified push endpoint")}
            api.signedPushEnvironment=build
            do {
                _=try await api.notificationSettings(scope:scope,device:device,op:"register",token:token)
                fatalError("Incorrect push environment or project accepted")
            }catch Issue.invalid{}
        }
        for reply in [["state":"on"],["state":"on","environment":"sandbox"]] {
            var api=Transport(profile:project,token:"fixture") {req in
                (try JSONSerialization.data(withJSONObject:reply),HTTPURLResponse(url:req.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            api.signedPushEnvironment="production"
            do {
                _=try await api.notificationSettings(scope:scope,device:device,op:"register",token:token)
                fatalError("Production accepted legacy or mismatched receipt")
            } catch Issue.invalid {}
        }
        print("PASS • signed push environment, exact account project, production receipts and staging isolation")
    }
}

extension Reconnect {
    @MainActor static func observationWindow(_ profile:Profile) async throws {
        let now=ContinuousClock.now
        var window=BoardTiming()
        window.received(start:now,changed:true)
        window.displayed(at:now.advanced(by:.milliseconds(14)))
        precondition(window.summary==nil)
        for n in 1...256 {
            window.received(start:now,changed:false)
            window.received(start:now.advanced(by:.milliseconds(n)),changed:true)
            window.displayed(at:now.advanced(by:.milliseconds(n+20)))
        }
        precondition(window.summary == .init(count:256,p95:264,p99:274))
        window.received(start:now,changed:true)
        window.interrupt()
        window.displayed(at:now.advanced(by:.seconds(20)))
        precondition(window.summary?.p99==274)
        window.received(start:now,changed:false)
        window.received(start:now.advanced(by:.seconds(1)),changed:true)
        window.displayed(at:now.advanced(by:.seconds(1)))
        precondition(window.summary == .init(count:256,p95:265,p99:275))

        // Exercise the real foreground monitor with an offline transport.
        // A transition becomes available just after the initial poll.
        let app=Studio(),scope=String(repeating:"a",count:40)
        let changed=String(repeating:"b",count:32),token=String(repeating:"b",count:64)
        app.space=Workspace(scope:scope,head:.init(revision:1,digest:String(repeating:"d",count:64)),
                            manifest:Manifest(v:1,revision:1,parent:"",files:[]))
        var requests=0
        @MainActor func board(_ req:URLRequest) async throws -> (Data,URLResponse) {
            let payload=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
            requests+=1
            let initial=requests==1
            let previous=String(repeating:"a",count:64)
            if initial {precondition(payload["ifBoardToken"]==nil)}
            else if requests==2 {precondition(payload["ifBoardToken"] as? String==previous)}
            let body:[String:Any]=["runs":[],"sources":[],"revision":initial ? "0":changed,"total":0,"hasMore":false,
                                   "observed":requests*1000,"boardToken":initial ? previous:token]
            return (try JSONSerialization.data(withJSONObject:body),HTTPURLResponse(url:req.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        app.testTransport=Transport(profile:profile,token:"fixture") {try await board($0)}
        let monitor=Task {await app.monitorWorkflows(focused:true)}
        defer {monitor.cancel();app.suspendDesktops()}
        for _ in 0..<600 where app.liveIndex?.revision != changed {try await Task.sleep(for:.milliseconds(10))}
        guard app.liveIndex?.revision==changed else{fatalError("No foreground monitor update")}
        app.boardDisplayed("0")
        precondition(app.foregroundTiming==nil)
        app.boardDisplayed(changed)
        app.boardDisplayed(changed)
        guard let result=app.foregroundTiming else {fatalError("No board timing window")}
        precondition(result.count==1 && result.p95>=1450 && result.p99==result.p95)
        app.suspendDesktops()
        precondition(app.foregroundTiming==nil)
        print("PASS • foreground monitor included the polling interval in an offline observed update window of \(result.p95) ms")
    }
}

extension Reconnect {
    @MainActor static func desktopControlRecovery(_ journal:Journal) async throws {
        func uuid()->String {UUID().uuidString.lowercased()}
        let owner=uuid(),phone=uuid(),feed=uuid(),session=uuid(),project=uuid()
        let scope=String(repeating:"b",count:40)
        let profile=try Profile.accountProject(project)
        typealias Route=DesktopControlIntent.Route
        let route=Route(owner:owner,project:project,phone:phone,scope:scope,feed:feed,session:session)
        var device=DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Desktop",session:session,online:true,age:0,last:nil)
        device.pauseVersion=1
        var run=DesktopActivity.Run(id:"idea",title:"Example",gate:"approved",updated:1,revision:nil,review:nil,
            tasks:[.init(id:"work",title:"Work",role:"qa",status:"running",deps:[],summary:"",attempts:1,retries:0)])
        run.controlRevision=String(repeating:"c",count:64)
        func store(_ route:Route)->DesktopControlStore {
            DesktopControlStore(journal:journal,owner:route.owner,project:route.project,scope:route.scope,feed:route.feed,idea:"idea",task:"work")
        }
        let intent=try DesktopControlIntent.make("pause-task",route:route,run:run,task:"work",device:device)
        // Match both the room and the desktop pause/resume adapter before saving a ticket.
        for task in ["qa.1","..","qa/work","qa\n",String(repeating:"a",count:129)] {
            var fields=intent.body;fields["task"]=task
            precondition(!DesktopControlIntent(route:route,body:fields).valid)
        }
        var boundary=intent.body;boundary["task"]="QA-1_"+String(repeating:"x",count:123)
        precondition(DesktopControlIntent(route:route,body:boundary).valid)
        try store(route).reserve(intent)
        var sends=0,probes=0
        let transport=Transport(profile:profile,token:"offline"){req in
            let url=req.url!
            precondition(url.path.hasSuffix("/desktop-requests/"+scope+"/"+feed) && req.httpMethod=="POST")
            let raw=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
            let op=raw["op"] as? String
            if op=="run-status" {
                probes+=1
                precondition(Set(raw.keys)==["op","request"] && raw["request"] as? [String:String]==intent.body)
            } else {
                sends+=1
                precondition(raw as? [String:String]==intent.body)
                if sends==1 {throw URLError(.timedOut)}
            }
            let state=sends==1 ? "absent":op=="run-status" ? "started":"queued"
            let data=try JSONEncoder().encode(["id":intent.body["id"]!,"op":"pause-task","state":state])
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        do {
            _=try await transport.controlWorkflow(intent,route:route,run:run,task:"work",device:device)
            fatalError("lost acknowledgement was treated as accepted")
        } catch is URLError {}
        let restored=try store(route).read()!
        precondition(restored==intent && sends==1 && probes==0)
        // A later competing action on the same desktop describes who is
        // queued. It cannot stand in for this timed-out ticket's status.
        let winner:[String:Any]=["id":uuid(),"op":"resume-task","state":"queued","created":123,
                                  "revision":String(repeating:"a",count:64)]
        let competing:[String:Any]=["v":1,"projectId":project,"requestId":restored.body["id"]!,
                                     "scope":scope,"feed":feed,"winner":winner,"error":"a request is pending"]
        let rawConflict=try JSONSerialization.data(withJSONObject:competing)
        var queries=0
        let unsupportedStatus=Transport(profile:profile,token:"offline"){req in
            queries+=1
            let sent=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
            precondition(sent["op"] as? String=="run-status")
            return (rawConflict,HTTPURLResponse(url:req.url!,statusCode:409,httpVersion:nil,headerFields:nil)!)
        }
        do {
            _=try await unsupportedStatus.workflowStatus(restored,route:route)
            fatalError("conflict was mistaken for our saved receipt")
        } catch Issue.conflict {}
        let stillSaved=try store(route).read()
        precondition(stillSaved==intent && queries==1 && sends==1)
        let path="desktop-requests/"+scope+"/"+feed
        let bound=ActionConflict.desktop(rawConflict,profile:profile,path:path,body:try JSONEncoder().encode(restored.body))!
        let app=Studio()
        app.paired=true;app.profile=profile
        app.space=Workspace(scope:scope,head:Pointer(revision:1,digest:String(repeating:"f",count:64)),
                            manifest:Manifest(v:1,revision:1,parent:"",files:[]))
        precondition(app.conflictMessage(bound,feed:feed)?.contains("Resume task")==true)
        precondition(app.conflictMessage(bound,feed:uuid())==nil && app.conflictMessage(bound,feed:feed,ticket:UUID())==nil)
        app.profile=try Profile.accountProject(uuid())
        precondition(app.conflictMessage(bound,feed:feed)==nil)
        app.profile=profile;app.paired=false
        precondition(app.conflictMessage(bound,feed:feed)==nil)
        print("PASS • a competing ticket never resolves a lost receipt or crosses a project switch")
        let alt=try DesktopControlIntent.make("resume-task",route:route,run:run,task:"work",device:device)
        do {try store(route).reserve(alt);fatalError()} catch Issue.stale {}
        do {try store(route).clear(alt);fatalError()} catch Issue.stale {}
        for mismatch in [
            Route(owner:uuid(),project:project,phone:phone,scope:scope,feed:feed,session:session),
            Route(owner:owner,project:uuid(),phone:phone,scope:scope,feed:feed,session:session),
            Route(owner:owner,project:project,phone:uuid(),scope:scope,feed:feed,session:session),
            Route(owner:owner,project:project,phone:phone,scope:String(repeating:"a",count:40),feed:feed,session:session),
            Route(owner:owner,project:project,phone:phone,scope:scope,feed:uuid(),session:session),
            Route(owner:owner,project:project,phone:phone,scope:scope,feed:feed,session:uuid())] {
            if mismatch.session==session && mismatch.phone==phone {
                let other=try store(mismatch).read()
                precondition(other==nil)
            }
            do {_=try await transport.workflowStatus(restored,route:mismatch);fatalError()} catch Issue.stale {}
            do {_=try await transport.controlWorkflow(restored,route:mismatch,run:run,task:"work",device:device);fatalError()} catch Issue.stale {}
        }
        var moved=run;moved.controlRevision=String(repeating:"e",count:64)
        do {_=try await transport.controlWorkflow(restored,route:route,run:moved,task:"work",device:device);fatalError()} catch Issue.stale {}
        do {_=try await transport.controlWorkflow(restored,route:route,run:run,task:nil,device:device);fatalError()} catch Issue.stale {}
        for status in [400,404,409] {
            let unsupported=Transport(profile:profile,token:"offline"){req in
                (Data(),HTTPURLResponse(url:req.url!,statusCode:status,httpVersion:nil,headerFields:nil)!)
            }
            do {_=try await unsupported.workflowStatus(restored,route:route);fatalError("server error treated as absence")} catch {}
        }
        for fields in [
            ["op":"pause-task","id":uuid(),"state":"absent"],
            ["op":"resume-task","id":intent.body["id"]!,"state":"absent"],
            ["op":"pause-task","id":intent.body["id"]!,"state":"absent","unexpected":"1"]] {
            let data=try JSONEncoder().encode(fields)
            precondition((try? restored.check(data,allowAbsent:true))==nil)
        }
        precondition(sends==1 && probes==0)
        guard case .absent=try await transport.workflowStatus(restored,route:route) else{fatalError()}
        precondition(sends==1 && probes==1)
        // Only after a separate, explicit retry and a second fresh lookup.
        guard case .absent=try await transport.workflowStatus(restored,route:route) else{fatalError()}
        let reply=try await transport.controlWorkflow(restored,route:route,run:run,task:"work",device:device)
        precondition(reply.state=="queued" && sends==2 && probes==2)
        guard case .found(let result)=try await transport.workflowStatus(restored,route:route) else{fatalError()}
        precondition(result.state=="started" && sends==2 && probes==3)
        try store(route).clear(restored)
        let cleared=try store(route).read()
        precondition(cleared==nil)
        print("PASS • exact desktop command recovery, explicit replay, original sessions, stale targets, ambiguous status and cross-account isolation")
    }
}
