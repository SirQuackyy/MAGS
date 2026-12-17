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
        print("Activity cursors, replacement, stale responses, history bounds, missing records and legacy fallback passed")
    }
}
