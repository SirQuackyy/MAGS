import Foundation

@main struct TimelineContract {
    static func main() throws {
        let scope=String(repeating:"e",count:40)
        let source="mac-"+UUID().uuidString.lowercased(),id=source+"/scenario"
        let initial=LiveRun(id:id,title:"Demo",state:"running",source:source,stamp:900,nodes:nil)
        let digest=String(repeating:"a",count:64)
        var timeline=LiveTimeline()
        func message(_ seq:Int64,_ key:String)->LiveMessage {
            LiveMessage(seq:seq,stamp:200,key:key,role:"qa",kind:"agent-message",title:"Update",text:"Step \(seq)",task:"qa")
        }
        func page(_ events:[LiveMessage],_ after:Int64,_ state:String="running",stamp:Int64=900,
                  reset:Bool=false,legacy:Bool=false,absent:Bool=false,streamScope:String?=nil)->LivePage {
            let row=LiveRun(id:id,title:"Demo",state:state,source:source,stamp:stamp,nodes:nil)
            let cursor=LivePage.Stream(scope:streamScope ?? scope,run:id,anchor:digest,after:after)
            return LivePage(runs:absent ? []:[row],events:events,stream:legacy ? nil:cursor,reset:reset)
        }
        func apply(_ page:LivePage)throws {try timeline.apply(page,scope:scope,initial:initial)}
        func reject(_ page:LivePage) {
            let old=(timeline.after,timeline.run?.state,timeline.messages.count,timeline.stream)
            do {try apply(page);preconditionFailure("invalid response accepted")} catch {}
            precondition(old.0==timeline.after && old.1==timeline.run?.state && old.2==timeline.messages.count && old.3==timeline.stream)
        }
        try apply(page([message(3,"first"),message(9,"next")],9))
        try apply(page([message(12,"next")],12,"done",stamp:100))
        precondition(timeline.run?.state=="done" && timeline.after==12)
        precondition(timeline.messages.map(\.seq)==[3,12])
        reject(page([message(14,"bad")],15))
        reject(page([message(14,"bad")],14,streamScope:String(repeating:"b",count:40)))
        reject(page([message(13,"bad"),message(15,"bad")],15))
        reject(page([message(11,"bad")],11))
        reject(page([message(1,"bad")],1,reset:true,legacy:true))
        try apply(page([message(1,"restored")],1,"paused",stamp:10,reset:true))
        precondition(timeline.after==1 && timeline.messages.map(\.key)==["restored"] && timeline.run?.state=="paused")
        try apply(page([],0,reset:true,absent:true))
        precondition(timeline.unavailable && timeline.run==nil && timeline.after==0 && timeline.messages.isEmpty)
        try apply(page([message(2,"live")],2,"done",stamp:901,legacy:true))
        try apply(page([],2,"running",stamp:50,legacy:true))
        precondition(timeline.run?.state=="done" && timeline.stream==nil && !timeline.unavailable)
        for batch in 1...21 {
            let base=Int64(batch*100)
            let rows=(1...100).map { i in message(base+Int64(i),"key\(base+Int64(i))") }
            try apply(page(rows,base+100))
        }
        precondition(timeline.messages.count==2000 && timeline.messages.first?.seq==201 && timeline.after==2200)
        try conditionalBoard(scope)
        for (message,title) in [
            ("Checking disk space for checkpoints · automatic retry","Checking disk space"),
            ("Low disk space · free at least 2 GiB for checkpoints","Low disk space"),
            ("Cannot read free disk space · check the project drive and permissions · automatic retry","Check desktop storage"),
            ("Disk check timed out · reconnect the project drive · automatic retry","Check desktop storage")
        ] {
            precondition(TaskRecovery(message)?.title==title)
            precondition(TaskRecovery(message+" /private/example")==nil)
        }
        try recoveryWire()
        try registrationWire()
        try sourceWire()
        taskGraphCounts()
        for size in [201,1001] {try checkWindows(scope,size)}
        if CommandLine.arguments.count==2 {try checkWire(CommandLine.arguments[1])}
        print("Timeline recovery, ordering, two-desktop reconnect and 201/1001-workflow paging passed")
    }
}

extension TimelineContract {
    static func registrationWire()throws {
        let feed=UUID().uuidString.lowercased()
        let state=LiveRun(id:"mac-"+feed+"/idea-0001-n"+String(repeating:"0",count:32),title:"Approval",
                          state:"waiting for registration",source:"mac-"+feed,stamp:1,nodes:nil)
        precondition(!state.active && state.recovery?.isRegistration==true)
        precondition(WorkflowVisibility.current.label(state)=="Approved · waiting for registration")
        precondition(WorkflowVisibility.offline.label(state)=="Last seen waiting for registration")
        for text in [TaskRecovery.registrationPending,TaskRecovery.registrationReview] {
            precondition(TaskRecovery(text+" /private/data")==nil)
        }
        for checked in [false,true] {
            let receipt=DesktopDevice.Receipt(id:UUID().uuidString,op:"approve",state:"started",verified:checked)
            precondition(receipt.message.contains("approved") && !receipt.message.contains("started"))
        }
        guard let file=ProcessInfo.processInfo.environment["MAGS_TEST_REGISTRATION_FEED_WIRE"] else{return}
        let raw=try JSONSerialization.jsonObject(with:Data(contentsOf:URL(fileURLWithPath:file))) as! [String:Any]
        let scope=raw["scope"] as! String
        let checkpoint=try JSONDecoder().decode(DesktopActivity.self,from:JSONSerialization.data(withJSONObject:raw["before"]!))
        let detail=try JSONDecoder().decode(LivePage.self,from:JSONSerialization.data(withJSONObject:raw["detail"]!))
        let run=checkpoint.items[0]
        precondition(run.gate=="approved" && !run.canRetry && run.stateLabel=="Approved · waiting for registration")
        precondition(run.displayTitle=="Co-op rescue" && run.tasks.allSatisfy{$0.recovery?.isRegistration==true})
        precondition(detail.runs[0].recovery==run.recovery && detail.runs[0].nodes?.allSatisfy{$0.recovery==run.recovery}==true)
        var window=LiveWorkflowWindow()
        for key in ["waiting","review","registered","started"] {
            let index=try LiveIndex.parse(raw[key] as! [String:Any],scope:scope)
            try window.receive(index)
            let live=window.runs[0]
            let progress=DesktopProgress.rows([checkpoint],live:[live])[0]
            let view=run.displaying(live,feed:checkpoint.feed)
            precondition(live.stamp==run.updated && progress.running==(key=="started"))
            switch key {
            case "waiting":precondition(view.hold==run.recovery && view.hold==progress.row.recovery)
            case "review":
                precondition(view.hold?.message==TaskRecovery.registrationReview)
                precondition(progress.row.recovery==view.hold)
            default:
                precondition(view.hold==nil && view.run.tasks.allSatisfy{$0.recovery==nil})
                precondition(progress.row.recovery==nil && progress.row.nodes?.allSatisfy{$0.recovery==nil}==true)
            }
        }
        print("Approved, waiting, review, registered and started desktop states passed through both Companion feeds")
    }

    // Set MAGS_TEST_RECOVERY_WIRE to the same temporary file when running
    // node --test integration/task-recovery-feed.test.mjs and this contract.
    static func recoveryWire()throws {
        guard let file=ProcessInfo.processInfo.environment["MAGS_TEST_RECOVERY_WIRE"] else{return}
        let raw=try Data(contentsOf:URL(fileURLWithPath:file))
        let data=try JSONSerialization.jsonObject(with:raw) as! [String:Any]
        let scope=data["scope"] as! String
        let desktop=try JSONDecoder().decode(DesktopActivity.self,from:JSONSerialization.data(withJSONObject:data["full"]!))
        let page=try JSONDecoder().decode(LivePage.self,from:JSONSerialization.data(withJSONObject:data["live"]!))
        let first=try LiveIndex.parse(data["board"] as! [String:Any],scope:scope)
        let changed=try LiveIndex.parse(data["changed"] as! [String:Any],scope:scope)
        let cleared=try LiveIndex.parse(data["clearedBoard"] as! [String:Any],scope:scope)
        let clearedLive=try JSONDecoder().decode(LivePage.self,from:JSONSerialization.data(withJSONObject:data["clearedLive"]!))
        let saved=desktop.items.first{$0.recovery != nil}!
        let id="mac-"+desktop.feed+"/"+saved.id
        let live=page.runs.first{$0.id==id}!
        let row=first.runs.first{$0.id==id}!
        let recovery=saved.recovery!
        precondition(saved.queueExplanation==recovery.message && saved.capacityWait)
        precondition(!saved.canRetry && row.recovery==recovery && live.recovery==recovery)
        precondition(live.nodes?.contains(where:{$0.recovery==recovery})==true)
        precondition(WorkflowVisibility.current.label(row)==recovery.title)
        let next=cleared.runs.first{$0.id==id}!
        precondition(next.hasWaitProjection && next.recovery==nil && row.stamp==next.stamp)
        var window=LiveWorkflowWindow()
        try window.receive(first)
        try window.receive(changed)
        let update=window.runs.first{$0.id==id}!
        precondition(update.stamp==row.stamp && update.recovery?.title=="Start unconfirmed")
        let merged=DesktopProgress.rows([desktop],live:[update]).first{$0.id==id}!.row
        precondition(merged.recovery==update.recovery && merged.nodes?.contains(where:{$0.recovery==recovery})==false)
        let detail=saved.displaying(update,feed:desktop.feed)
        precondition(detail.hold==update.recovery && detail.run.tasks.allSatisfy{$0.recovery==nil})
        precondition(saved.displaying(update,feed:"another").hold==recovery)
        precondition(saved.displaying(next,feed:desktop.feed).hold==nil)
        try window.receive(cleared)
        precondition(window.runs.first{$0.id==id}?.recovery==nil)
        precondition(DesktopProgress.rows([desktop],live:cleared.runs).first{$0.id==id}?.row.recovery==nil)
        var timeline=LiveTimeline()
        try timeline.apply(page,scope:scope,initial:row)
        precondition(timeline.run?.recovery==recovery)
        try timeline.apply(clearedLive,scope:scope,initial:row)
        precondition(timeline.run?.recovery==nil && timeline.run?.nodes?.allSatisfy{$0.recovery==nil}==true)
        print("Desktop checkpoint, live task detail and compact recovery/clear responses passed")
    }

    static func checkWindows(_ scope:String,_ size:Int)throws {
        let feeds=["00000000-0000-4000-8000-000000000001","00000000-0000-4000-8000-000000000002"]
        let sessions=feeds.map{_ in UUID().uuidString.lowercased()}
        func device(_ i:Int,session:String?=nil,online:Bool=true,age:Int=0)throws->DesktopDevice {
            let value:[String:Any]=["feed":feeds[i],"session":session ?? sessions[i],"online":online,"age":age,"label":"Desktop"]
            return try JSONDecoder().decode(DesktopDevice.self,from:JSONSerialization.data(withJSONObject:value))
        }
        let devices=try [device(0),device(1)]
        let sources=feeds.indices.map { i in
            LiveIndex.Source(source:"mac-"+feeds[i],running:1,total:size,observed:1000,session:sessions[i])
        }
        var rows=[LiveRun]()
        for n in [0]+Array((1..<size).reversed()) {
            for i in feeds.indices {
                let source=sources[i].source
                let state=n==0 ? (i==0 ? "running":"checking merge"):"done"
                rows.append(LiveRun(id:source+"/r"+String(n),title:"Demo",state:state,source:source,stamp:Int64(n+1),nodes:nil))
            }
        }
        let revision=String(repeating:"b",count:32)
        func page(_ start:Int,swap:Bool=false,key:String?=nil)->LiveIndex {
            let end=min(start+250,rows.count)
            var chunk=Array(rows[start..<end])
            if swap {chunk.swapAt(0,1)}
            let last=chunk.last!
            let next=LiveIndex.Cursor(scope:scope,revision:key ?? revision,id:last.id,stamp:last.stamp,active:last.active ? 1:0)
            return LiveIndex(runs:chunk,total:rows.count,sources:sources,revision:key ?? revision,observed:2000,hasMore:end<rows.count,
                             reset:nil,next:end<rows.count ? next:nil)
        }
        var window=LiveWorkflowWindow()
        let first=page(0)
        try window.receive(first)
        let checked=Date(timeIntervalSince1970:100)
        func sourceView(_ peers:[DesktopDevice],elapsed:Double=0,down:Bool=false)->WorkflowSources {
            WorkflowSources(peers,index:first,liveChecked:checked,deviceCheck:checked,delayed:down,deviceError:false,
                            now:checked.addingTimeInterval(elapsed))
        }
        let fresh=sourceView(devices)
        precondition(fresh.visibility(rows[0]) == .current && fresh.visibility(rows[1]) == .current)
        let replacement=try sourceView([device(0,session:UUID().uuidString.lowercased()),device(1)])
        precondition(replacement.visibility(rows[0]) == .checking && replacement.visibility(rows[1]) == .current)
        let disconnected=try sourceView([device(0,online:false),device(1,age:74)],elapsed:1)
        precondition(disconnected.visibility(rows[0]) == .offline && disconnected.visibility(rows[1]) == .unavailable)
        precondition(disconnected.visibility(rows[0]).label(rows[0])=="Last seen running")
        precondition(sourceView(devices,elapsed:74).visibility(rows[0]) == .unavailable)
        precondition(sourceView(devices,down:true).visibility(rows[1]) == .unavailable)
        precondition(first.active(devices:devices,elapsed:0)==2)
        precondition(fresh.hasDesktopUpdates)
        // A legacy page can confirm these rows per session without
        // supplying an authoritative fleet-wide running total.
        let legacy=LiveIndex(runs:Array(rows.prefix(2)),total:nil,sources:nil,
                             revision:nil,observed:nil,hasMore:nil,reset:nil,next:nil)
        let polledSessions=Dictionary(uniqueKeysWithValues:devices.compactMap { peer in
            peer.session.map{(peer.feed,$0)}
        })
        let legacyPeers=devices.map { peer in
            DesktopDevice(reviewVersion:2,tool:nil,feed:peer.feed,label:peer.label,
                          session:peer.session,online:true,age:1,last:nil)
        }
        let legacyView=WorkflowSources(legacyPeers,index:legacy,liveChecked:checked,deviceCheck:checked,
                                       delayed:false,deviceError:false,now:checked,polledSessions:polledSessions)
        precondition(legacyView.hasDesktopUpdates && legacy.active(devices:legacyPeers,elapsed:0)==nil)
        precondition(legacyView.visibility(rows[0]) == .current && legacyView.visibility(rows[1]) == .current)
        let firstPeer=legacyPeers[0]
        let renewed=DesktopDevice(reviewVersion:2,tool:nil,feed:firstPeer.feed,label:firstPeer.label,
                                  session:UUID().uuidString.lowercased(),online:true,age:1,last:nil)
        let changed=WorkflowSources([renewed,legacyPeers[1]],index:legacy,liveChecked:checked,deviceCheck:checked,
                                    delayed:false,deviceError:false,now:checked,polledSessions:polledSessions)
        precondition(changed.visibility(rows[0]) == .checking && changed.visibility(rows[1]) == .current)
        let unbound=WorkflowSources(legacyPeers,index:legacy,liveChecked:checked,deviceCheck:checked,
                                    delayed:false,deviceError:false,now:checked)
        precondition(!unbound.hasDesktopUpdates)

        let initial=window.next
        do {try window.receive(page(250,swap:true),after:initial);preconditionFailure("reversed tie accepted")} catch {}
        precondition(window.runs.count==250 && window.next==initial)
        while let next=window.next {
            try window.receive(page(window.runs.count),after:next)
            let accepted=try window.receive(first)
            precondition(!accepted)
        }
        precondition(window.runs.map(\.id)==rows.map(\.id))
        try window.receive(page(0,key:String(repeating:"e",count:32)))
        do {try window.receive(page(250),after:initial);preconditionFailure("stale window accepted")} catch {}
        precondition(window.runs.count==250)
    }

    // Optional Node-generated pages exercise the exact deployed response shape.
    static func checkWire(_ path:String)throws {
        let data=try Data(contentsOf:URL(fileURLWithPath:path))
        let fixture=try JSONSerialization.jsonObject(with:data) as! [String:Any]
        let scope=fixture["scope"] as! String
        for entry in fixture["windows"] as! [[String:Any]] {
            var window=LiveWorkflowWindow()
            for raw in entry["pages"] as! [[String:Any]] {
                let cursor=window.next
                let page=try LiveIndex.parse(raw,scope:scope,after:cursor)
                try window.receive(page,after:cursor)
            }
            precondition(window.next==nil && window.runs.count==entry["total"] as! Int)
            precondition(window.runs.filter(\.active).count==2)
        }
        let stream=try JSONDecoder().decode([LivePage].self,from:JSONSerialization.data(withJSONObject:fixture["timeline"]!))
        var timeline=LiveTimeline()
        let initial=stream[0].runs[0]
        for page in stream {try timeline.apply(page,scope:scope,initial:initial)}
        precondition(timeline.messages.count==137 && timeline.messages.first?.key=="replacement-1")
        print("Service output decoded through live Companion pages and a restored timeline")
    }
}

extension TimelineContract {
    static func conditionalBoard(_ scope:String)throws {
        let token=String(repeating:"f",count:64),server:Int64=100_000
        let checked=Date(timeIntervalSince1970:100)
        let feed=UUID().uuidString.lowercased(),session=UUID().uuidString.lowercased()
        let source="mac-"+feed
        let snapshot:[String:Any]=["boardToken":token,"revision":String(repeating:"d",count:32),"observed":server,
            "total":1,"hasMore":false,"sources":[["source":source,"session":session,"running":1,"total":1,"observed":server-74_000]],
            "runs":[["id":source+"/demo","source":source,"state":"running","title":"Demo","stamp":50]]]
        func device(_ id:String,_ session:String)throws -> DesktopDevice {
            let fields:[String:Any]=["feed":id,"session":session,"age":1,"online":true,"label":"Desk"]
            return try JSONDecoder().decode(DesktopDevice.self,from:JSONSerialization.data(withJSONObject:fields))
        }
        let devices=try [device(feed,session)]
        let load=try LiveBoardRead.decode(snapshot,scope:scope,requested:checked,token:nil,prior:nil,checked:nil)
        precondition(load.token==token && !load.unchanged && !load.needsPresence(devices))
        let other=try device(UUID().uuidString.lowercased(),session),restarted=try device(feed,UUID().uuidString.lowercased())
        precondition(load.needsPresence([other]) && load.needsPresence([restarted]))
        precondition(load.page.active(devices:devices,elapsed:0)==1)
        let now=checked.addingTimeInterval(2)
        let same:[String:Any]=["unchanged":true,"boardToken":token,"observed":server+2_000,"scope":scope]
        func reply(_ change:[String:Any]) throws -> LiveBoardRead {
            try LiveBoardRead.decode(same.merging(change){_,v in v},scope:scope,requested:now,
                                     token:token,prior:load.page,checked:load.checked)
        }
        for response in [try reply([:]),try reply(["observed":server])] {
            precondition(response.unchanged && response.page.runs.first?.id==source+"/demo")
            precondition(response.page.sources?.first?.observed==server-74_000)
            precondition(response.page.active(devices:devices,elapsed:now.timeIntervalSince(response.checked))==nil)
        }
        for change:[String:Any] in [["scope":String(repeating:"2",count:40)],["boardToken":String(repeating:"a",count:64)],
                ["unchanged":1],["unchanged":false],["observed":server-1],["observed":true],["runs":[]],["reset":true]] {
            precondition((try? reply(change))==nil)
        }
        precondition((try? LiveBoardRead.decode(same,scope:scope,requested:now,token:nil,prior:nil,checked:nil))==nil)
        var old=snapshot
        old["boardToken"]=nil
        let legacy=try LiveBoardRead.decode(old,scope:scope,requested:now,token:token,prior:load.page,checked:checked)
        precondition(!legacy.unchanged && legacy.token==nil)
        for malformed:Any in [NSNull(),false,String(repeating:"B",count:64),"short"] {
            old["boardToken"]=malformed
            precondition((try? LiveBoardRead.decode(old,scope:scope,requested:now,token:nil,prior:nil,checked:nil))==nil)
        }
        print("PASS • conditional board receipts preserve heartbeat age, source identity, scope and legacy behavior")
    }
}

extension TimelineContract {
    private struct SourceCase:Decodable {
        let devices:[DesktopDevice]
        let page:LiveIndex
        var view:WorkflowSources {
            let now=Date(timeIntervalSince1970:100)
            return WorkflowSources(devices,index:page,liveChecked:now,deviceCheck:now,
                                   delayed:false,deviceError:false,now:now)
        }
    }

    static func sourceWire()throws {
        let now=Date(timeIntervalSince1970:100)
        let empty=WorkflowSources([],index:nil,liveChecked:now,deviceCheck:now,delayed:false,deviceError:false,now:now)
        for key in ["cloud","other","mac-broken","mac-00000000-0000-0000-0000-000000000000"] {
            let run=LiveRun(id:key+"/idea-0001",title:"Draft",state:"running",source:key,stamp:1,nodes:nil)
            precondition(!empty.canJoinCheckpoint(run))
            precondition(empty.visibility(run) == (key=="cloud" ? .current:.unavailable))
            precondition(empty.icon(run) == (key=="cloud" ? "icloud":"questionmark.circle"))
        }
        guard let path=ProcessInfo.processInfo.environment["MAGS_TEST_SOURCE_WIRE"] else{return}
        let data=try Data(contentsOf:URL(fileURLWithPath:path))
        let cases=try JSONDecoder().decode([String:SourceCase].self,from:data)
        guard let typed=cases["typed"],let stale=cases["stale"],let replaced=cases["replaced"],
              let legacy=cases["legacy"] else{throw Issue.invalid}
        let feeds=(1...3).map{"00000000-0000-4000-8000-00000000000"+String($0)}
        let labels=["macOS","Windows","Linux"]
        for value in [typed,replaced,legacy] {
            let view=value.view
            precondition(value.page.active(devices:value.devices,elapsed:0)==2)
            precondition(Set(value.devices.map(\.name)).count==3)
            precondition(value.page.currentDesktopRuns(devices:value.devices).count==3)
            for run in value.page.runs {
                precondition(view.canJoinCheckpoint(run) && view.visibility(run) == .current)
                precondition(view.icon(run)=="desktopcomputer")
                precondition(run.id==run.source+"/idea-0001")
            }
        }
        for (feed,platform) in zip(feeds,labels) {
            guard let device=typed.devices.first(where:{$0.feed==feed}),
                  let source=typed.page.sources?.first(where:{$0.origin.feed==feed}) else{throw Issue.invalid}
            precondition(device.name.contains(platform) && device.name.contains("Studio"))
            precondition(device.platformName==platform && source.matches(device) && source.name==device.name)
            precondition(device.workflowFeatures?.contains("Reviews")==true && device.workflowFeatures?.contains("Handoff")==true)
        }
        precondition(legacy.devices.allSatisfy{$0.sourceInfo==nil && $0.workflowFeatures==nil && $0.platformName=="Desktop"})
        guard let old=stale.page.runs.first(where:{$0.origin.feed==feeds[1]}),
              let new=replaced.devices.first(where:{$0.feed==feeds[1]}) else{throw Issue.invalid}
        precondition(stale.view.visibility(old) == .checking && !stale.view.canJoinCheckpoint(old))
        precondition(stale.page.active(devices:stale.devices,elapsed:0)==nil)
        precondition(!stale.page.currentDesktopRuns(devices:stale.devices).contains{$0.id==old.id})
        precondition(stale.page.runs.filter{$0.id != old.id}.allSatisfy{stale.view.visibility($0) == .current})
        precondition(new.platformName=="macOS" && replaced.view.canJoinCheckpoint(old))
        let untyped=LiveIndex(runs:typed.page.runs,total:nil,sources:nil,revision:nil,observed:nil,hasMore:nil,reset:nil,next:nil)
        let typedWithoutInventory=SourceCase(devices:typed.devices,page:untyped)
        precondition(!typedWithoutInventory.view.canJoinCheckpoint(old) && typedWithoutInventory.view.visibility(old) != .current)
        precondition(untyped.currentDesktopRuns(devices:typed.devices).isEmpty)
        precondition(SourceCase(devices:legacy.devices,page:untyped).view.canJoinCheckpoint(old))
        // A matching feed and session alone cannot identify a replacement.
        let raw=try JSONSerialization.jsonObject(with:data) as! [String:Any]
        var damaged=raw["typed"] as! [String:Any]
        var board=damaged["page"] as! [String:Any]
        var inventory=board["sources"] as! [[String:Any]]
        guard let index=inventory.firstIndex(where:{$0["source"] as? String==old.source}) else{throw Issue.invalid}
        let original=inventory[index]["sourceInfo"] as! [String:Any]
        for replacement in [String(repeating:"a",count:64),"broken"] {
            var info=original
            info["installation"]=replacement
            inventory[index]["sourceInfo"]=info
            board["sources"]=inventory
            damaged["page"]=board
            let item=try JSONDecoder().decode(SourceCase.self,from:JSONSerialization.data(withJSONObject:damaged))
            precondition(item.page.active(devices:item.devices,elapsed:0)==nil)
            precondition(!item.view.canJoinCheckpoint(old) && item.view.visibility(old) != .current)
            precondition(item.view.icon(old) != "icloud")
        }
        print("Typed desktop names, authority-neutral capabilities, replacement sessions and legacy source fallback passed")
    }
}

extension TimelineContract {
    static func taskGraphCounts() {
        let source="mac-00000000-0000-4000-8000-000000000001"
        let prefix=(0..<160).map{LiveNode(id:"t\($0)",title:"Task \($0)",role:"test",status:"done",deps:[],summary:nil)}
        let all=prefix+[LiveNode(id:"last",title:"Final task",role:"qa",status:"running",deps:["t159"],summary:nil)]
        let row=LiveRun(id:source+"/large",title:"Large",state:"running",source:source,stamp:23,nodes:prefix)
        let capped=TaskGraphPreview(row,checkpoint:nil)
        precondition(capped.progress.total==nil && capped.progress.hint != nil)
        precondition(capped.progress.label=="160 loaded · 160 complete")
        let short=TaskGraphProgress(nodes:Array(prefix.prefix(159)))
        precondition(short.showsAll && short.label=="159 of 159 complete")
        precondition(!TaskGraphProgress(nodes:Array(prefix.prefix(10)),complete:false).showsAll)
        let exact=TaskGraphProgress(nodes:prefix,complete:true)
        precondition(exact.showsAll && exact.label=="160 of 160 complete" && exact.hint==nil)
        let paged=TaskGraphProgress(nodes:prefix,complete:false,total:161,done:160)
        precondition(!paged.showsAll && paged.label=="160 of 161 complete")
        precondition(paged.hint=="Showing 160 of 161 tasks.")
        precondition(TaskGraphProgress(nodes:all,total:161,done:161).total==nil)
        precondition(TaskGraphProgress(nodes:prefix,total:159,done:159).total==nil)
        precondition(TaskGraphProgress(nodes:prefix,complete:false,total:160,done:160).total==nil)
        precondition(TaskGraphProgress(nodes:prefix,total:163,done:159).total==nil)
        var saved=DesktopActivity.Run(id:"large",title:"Large",gate:"approved",updated:row.stamp,
            revision:String(repeating:"a",count:64),review:nil,tasks:all.map{
                DesktopActivity.Step(id:$0.id,title:$0.title,role:$0.role,status:$0.status,
                                     deps:$0.deps,summary:nil,attempts:1,retries:0)
            })
        var empty=row
        empty.nodes=[]
        precondition(TaskGraphPreview(empty,checkpoint:saved,fallback:all).nodes.isEmpty)
        var absent=row
        absent.nodes=nil
        precondition(TaskGraphPreview(absent,checkpoint:nil,fallback:prefix).progress.total==nil)
        precondition(TaskGraphPreview(absent,checkpoint:saved).progress.total==161)
        let waiting=TaskGraphPreview(row,checkpoint:saved,fallback:all,pending:true)
        precondition(waiting.nodes.isEmpty && waiting.progress.total==nil)
        let restored=TaskGraphPreview(row,checkpoint:saved)
        precondition(restored.nodes.last?.id=="last" && restored.progress.label=="160 of 161 complete")
        let newer=LiveRun(id:row.id,title:row.title,state:row.state,source:source,stamp:24,nodes:prefix)
        precondition(TaskGraphPreview(newer,checkpoint:saved).progress.total==nil)
        var incomplete=saved
        incomplete.activity=DesktopActivity.Activity(v:2,phase:"running",active:1,affected:0,releases:0,downstream:nil,
                                                     revision:1,observed:23,completed:160,total:162)
        precondition(TaskGraphPreview(row,checkpoint:incomplete).progress.total==nil)
        saved.tasks.removeFirst()
        precondition(TaskGraphPreview(row,checkpoint:saved).progress.total==nil)
        print("Capped task previews, exact totals and matching checkpoint recovery passed")
    }
}
