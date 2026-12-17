import Foundation

@main struct DetailIdentity {
    typealias Wire=[String:Any]
    static let scope=String(repeating:"4",count:40)
    static let account=UUID()
    static let feed="10000000-0000-4000-8000-000000000001"
    static let session="20000000-0000-4000-8000-000000000002"
    static let source=WorkflowSource.key(for:feed)
    static let run=source+"/idea-1"
    static let initial=LiveRun(id:run,title:"Studio",state:"running",source:source,stamp:1,nodes:nil)
    static func info(_ installation:String,_ session:String=session,_ platform:String="linux",name:String="Studio")->Wire {
        ["v":1,"kind":"desktop","platform":platform,"installation":String(repeating:installation,count:64),
         "name":name,"feed":feed,"session":session,"capabilities":["activity"]]
    }
    static func decode<T:Decodable>(_ object:Wire)throws->T {
        try JSONDecoder().decode(T.self,from:JSONSerialization.data(withJSONObject:object))
    }
    static func fixture(_ value:Wire)throws->(DesktopDevice,LiveIndex) {
        let row:Wire=["source":source,"session":value["session"]!,"sourceInfo":value,
                      "total":1,"running":1,"observed":1]
        let peer:DesktopDevice=try decode(["feed":feed,"label":value["name"]!,"session":value["session"]!,
                                           "online":true,"age":0,"sourceInfo":value])
        let index:LiveIndex=try decode(["runs":[],"sources":[row],"observed":2])
        return (peer,index)
    }
    static func files(_ hex:String)->[Entry] {
        let hash=String(repeating:hex,count:64)
        return [Entry(path:"Docs/Studio/Desktop/"+feed+".json",blob:Entry.Blob(h:hash,size:1,parts:[hash]))]
    }
    static func page(_ value:Wire?,pending:Bool=false,seq:Int=1)throws->LivePage {
        let nodes:[Wire]=pending ? []:[["id":"run","title":"Current task","role":"qa","status":"running","deps":[]]]
        let item:Wire=["id":run,"title":"Studio","source":source,"state":"running","stamp":1,"nodes":nodes]
        let event:Wire=["seq":seq,"stamp":1,"key":"event","role":"qa","kind":"state","title":"QA","text":"History","task":"run"]
        let cursor:Wire=["scope":scope,"run":run,"anchor":String(repeating:"e",count:64),"after":seq]
        var data:Wire=["runs":[item],"events":[event],"stream":cursor,"detailPending":pending]
        data["sourceInfo"]=value
        data["sourceSession"]=value?["session"]
        return try decode(data)
    }
    static func main()throws {
        var bindings=DesktopDetailBindings(),timeline=LiveTimeline()
        let first=info("a"),second=info("b"),oldFiles=files("a"),newFiles=files("b")
        let old=try fixture(first),new=try fixture(second)
        func context()->LiveDetailContext? {bindings.context(initial,account:account,scope:scope)}
        bindings.observe([old.0],index:old.1,files:oldFiles)
        let before=context()!
        timeline.bind(before)
        try timeline.apply(page(first),scope:scope,initial:initial,request:before)
        precondition(timeline.after==1 && timeline.run?.nodes?.count==1 && timeline.messages.count==1)
        // Same source, session, timestamp and account. The other channel can
        // still be on the earlier installation when the new pulse arrives.
        bindings.observe([new.0],index:old.1,files:oldFiles)
        precondition(context()==nil && bindings.detached(oldFiles)==[feed])
        timeline.bind(context())
        precondition(timeline.messages.isEmpty && timeline.run==nil && timeline.stream==nil && timeline.after==0)
        bindings.observe([new.0],index:new.1,files:oldFiles)
        let after=context()!
        precondition(after != before && bindings.detached(oldFiles)==[feed] && bindings.detached(newFiles).isEmpty)
        timeline.bind(after)
        func reject(_ response:LivePage,_ request:LiveDetailContext) {
            do {
                try timeline.apply(response,scope:scope,initial:initial,request:request)
                preconditionFailure("Unrelated source updated the task detail")
            } catch {}
        }
        reject(try page(first),before)
        reject(try page(first),after)
        do {
            try timeline.apply(page(nil),scope:scope,initial:initial,request:after)
            preconditionFailure("Unbound detail accepted for a typed publisher")
        } catch let error as LiveDetailIssue {
            precondition(error.localizedDescription.contains("Update the MAGS service"))
        }
        reject(try page(info("b",session,"windows")),after)
        var damaged=try page(second)
        damaged.sourceSession=feed
        reject(damaged,after)
        damaged=try page(second)
        damaged.detailPending=true
        reject(damaged,after)
        precondition(timeline.messages.isEmpty && timeline.run==nil && timeline.after==0)
        try timeline.apply(page(second),scope:scope,initial:initial,request:after)
        try timeline.apply(page(second,pending:true,seq:2),scope:scope,initial:initial,request:after)
        precondition(timeline.detailPending && timeline.run?.nodes?.isEmpty==true &&
                     timeline.messages.isEmpty && timeline.stream==nil && timeline.after==0)
        try timeline.apply(page(second),scope:scope,initial:initial,request:after)
        precondition(!timeline.detailPending && timeline.run?.nodes?.count==1 && timeline.after==1)
        let renamed=try fixture(info("b",name:"Art"))
        bindings.observe([renamed.0],index:renamed.1,files:newFiles)
        precondition(context()==after && bindings.detached(newFiles).isEmpty)
        let restart=try fixture(info("b",feed))
        bindings.observe([restart.0],index:restart.1,files:newFiles)
        precondition(context() != after && bindings.detached(newFiles).isEmpty)
        bindings.observe([new.0],index:new.1,files:newFiles)
        let restored=context()!
        precondition(restored != after && restored.publisher==after.publisher)
        timeline.bind(restored)
        reject(try page(second),after)
        let another=bindings.context(initial,account:UUID(),scope:scope)!
        reject(try page(second),another)
        let shifted=bindings.context(initial,account:account,scope:String(repeating:"f",count:40))!
        reject(try page(second),shifted)
        var obsolete=restored
        obsolete.foreground=UUID()
        reject(try page(second),obsolete)
        precondition(timeline.messages.isEmpty && timeline.run==nil)
        let legacy=LiveDetailContext(account:account,scope:scope,run:run,
            publisher:DetailPublisher(source:source,session:session,info:nil)!,epoch:nil)
        timeline.bind(legacy)
        try timeline.apply(page(nil),scope:scope,initial:initial,request:legacy)
        precondition(timeline.after==1)
        var wrong=try page(nil,seq:2)
        wrong.sourceSession=feed
        reject(wrong,legacy)
        precondition(timeline.after==1)
        for (value,phrase) in [("capacity","sync limit"),("private-or-invalid","restricted data"),
                               ("sensitive data","complete plan"),("","complete plan")] {
            var data:Wire=["id":"idea-1","title":"Review","gate":"awaiting-approval","tasks":[],"updated":1]
            if !value.isEmpty {data["reviewUnavailable"]=value}
            let row:DesktopActivity.Run=try decode(data)
            precondition(row.plan==nil && row.reviewExplanation.contains(phrase) && !row.reviewExplanation.contains("sensitive data"))
        }
        if let path=ProcessInfo.processInfo.environment["MAGS_TEST_DETAIL_WIRE"] {try wire(path)}
        try paging(first)
        if let path=ProcessInfo.processInfo.environment["MAGS_TEST_TASK_GRAPH_WIRE"] {
            try taskGraphWire(path)
        }
        print("Detail identity, interrupted publication, retained history, late replies and unverified plan reasons passed")
    }

    static func paging(_ sourceInfo:Wire)throws {
        let source:WorkflowSourceInfo=try decode(sourceInfo)
        let publisher=DetailPublisher(source:self.source,session:session,info:source)!
        let context=LiveDetailContext(account:account,scope:scope,run:run,publisher:publisher,epoch:nil)
        let parent:Wire=["scope":scope,"feed":feed,"session":session,"installation":sourceInfo["installation"]!,
                         "platform":sourceInfo["platform"]!,"workflow":"idea-1","state":"running","stamp":1]
        let firstNode:Wire=["id":"one","title":"First task","role":"qa","status":"done","deps":[]]
        let lastNode:Wire=["id":"two","title":"Later task","role":"qa","status":"running","deps":["one"]]
        let revision=String(repeating:"f",count:64)
        func graph(part:Int,node:Wire,parent:Wire)throws->LiveTaskPage {
            try decode(["v":1,"parent":parent,"total":2,"done":1,"revision":revision,
                        "part":part,"offset":part,"nodes":[node],
                        "next":part==0 ? ["revision":revision,"part":1] as Wire:NSNull()])
        }
        var response=try page(sourceInfo)
        response.taskPage=try graph(part:0,node:firstNode,parent:parent)
        var window=LiveTaskWindow()
        try window.observe(response,run:initial,context:context)
        precondition(window.nodes.count==1)
        let next=window.next!
        for invalid in [
            try graph(part:1,node:firstNode,parent:parent),
            try graph(part:1,node:lastNode,parent:parent.merging(["installation":String(repeating:"b",count:64)]){_,value in value})
        ] {
            do {
                try window.append(invalid,run:initial,context:context,cursor:next)
                preconditionFailure("An invalid graph page was copied into the task list")
            } catch Issue.invalid {}
            precondition(window.next==next && window.nodes.count==1)
        }
        try window.append(graph(part:1,node:lastNode,parent:parent),run:initial,context:context,cursor:next)
        try window.observe(response,run:initial,context:context)
        precondition(window.next==nil && window.nodes.map(\.id)==["one","two"])
        response.taskPage=nil
        response.taskUnchanged=revision
        try window.observe(response,run:initial,context:context)
        precondition(window.nodes.count==2)
        response.taskUnchanged=nil
        response.taskGraphPending=true
        try window.observe(response,run:initial,context:context)
        precondition(window.nodes.isEmpty && window.first==nil)
    }

    private struct GraphWire:Decodable {
        let scope:String
        let result:LivePage
        let tail:[TaskPageReply]
        let unchanged:LivePage
    }
    static func taskGraphWire(_ path:String)throws {
        let fixture=try JSONDecoder().decode(GraphWire.self,from:Data(contentsOf:URL(fileURLWithPath:path)))
        let row=fixture.result.runs[0]
        let publisher=DetailPublisher(source:row.source,session:fixture.result.sourceSession,info:fixture.result.sourceInfo)!
        let context=LiveDetailContext(account:account,scope:fixture.scope,run:row.id,publisher:publisher,epoch:nil)
        var window=LiveTaskWindow()
        try window.observe(fixture.result,run:row,context:context)
        precondition(window.nodes.count==160 && window.first?.total==1001 && window.first?.done==1000)
        for response in fixture.tail {
            try window.append(response.taskPage!,run:row,context:context,cursor:window.next!)
        }
        try window.observe(fixture.unchanged,run:row,context:context)
        precondition(window.nodes.count==1001 && window.nodes.last?.status=="running" && window.next==nil)
        precondition(window.nodes.last?.summary=="Updated after the first manifest commit")
        print("Account handler task pagination reached task 1001 and preserved pages after refresh")
    }

    private struct Sample:Decodable {
        let page:LiveIndex
        let devices:[DesktopDevice]
        let detail:LivePage
    }
    private struct Fixture:Decodable {
        let scope:String
        let original,pending,replacement:Sample
    }
    static func wire(_ path:String)throws {
        let fixture=try JSONDecoder().decode(Fixture.self,from:Data(contentsOf:URL(fileURLWithPath:path)))
        let first=fixture.original,later=fixture.pending,current=fixture.replacement
        guard let run=first.detail.runs.first,let feed=run.origin.feed,
              let row=first.page.runs.first(where:{$0.id==run.id}),
              let pending=later.detail.runs.first,let fresh=current.detail.runs.first,
              let oldNodes=run.nodes,!oldNodes.isEmpty,let newNodes=fresh.nodes,!newNodes.isEmpty else{throw Issue.invalid}
        precondition(run.id==pending.id && pending.id==fresh.id && run.stamp==pending.stamp && pending.stamp==fresh.stamp)
        precondition(later.detail.detailPending==true && pending.nodes?.isEmpty==true && current.detail.detailPending != true)
        precondition(oldNodes.count==160 && oldNodes.allSatisfy{$0.status=="done"} && run.active)
        precondition(TaskGraphPreview(run,checkpoint:nil).progress.total==nil)
        precondition(newNodes.count==3 && newNodes.last?.status=="running")
        precondition(TaskGraphPreview(fresh,checkpoint:nil).progress.total==3)
        var bindings=DesktopDetailBindings(),timeline=LiveTimeline()
        func observe(_ sample:Sample)throws->LiveDetailContext {
            guard let peer=sample.devices.first(where:{$0.feed==feed}),
                  let entry=sample.page.sources?.first(where:{$0.origin.feed==feed}),entry.matches(peer) else{throw Issue.invalid}
            bindings.observe(sample.devices,index:sample.page,files:[])
            guard let link=bindings.context(row,account:account,scope:fixture.scope) else{throw Issue.invalid}
            return link
        }
        let original=try observe(first)
        timeline.bind(original)
        try timeline.apply(first.detail,scope:fixture.scope,initial:row,request:original)
        precondition(timeline.run?.nodes?.map(\.id)==oldNodes.map(\.id))
        let next=try observe(later)
        precondition(original.publisher.session==next.publisher.session && original.publisher.installation != next.publisher.installation)
        timeline.bind(next)
        precondition(timeline.run==nil && timeline.messages.isEmpty && timeline.after==0)
        for key in [original,next] {
            do {
                try timeline.apply(first.detail,scope:fixture.scope,initial:row,request:key)
                preconditionFailure("Old service detail attached to a different publisher")
            } catch Issue.stale {}
        }
        try timeline.apply(later.detail,scope:fixture.scope,initial:row,request:next)
        precondition(timeline.detailPending && timeline.messages.isEmpty && timeline.run?.nodes?.isEmpty==true)
        precondition(TaskGraphPreview(pending,checkpoint:nil,fallback:oldNodes,pending:timeline.detailPending).nodes.isEmpty)
        let renewed=try observe(current)
        precondition(renewed==next)
        try timeline.apply(current.detail,scope:fixture.scope,initial:row,request:renewed)
        precondition(!timeline.detailPending && timeline.run?.nodes?.map(\.id)==newNodes.map(\.id))
        precondition(timeline.messages.map(\.key)==current.detail.events.map(\.key))
        precondition(!first.detail.events.isEmpty && Set(first.detail.events.map(\.key)).isSubset(of:Set(timeline.messages.map(\.key))))
        print("Account handler detail wire, changed installation at equal session and stamp, and first matching replacement graph passed")
    }
}
