import Foundation

@main struct ActivityContract {
    static func main() throws {
        let scope=String(repeating:"a",count:40)
        let feeds=(0..<2).map{ _ in UUID().uuidString.lowercased() }
        let sessions=feeds.map{ _ in UUID().uuidString.lowercased() }
        func device(_ n:Int,online:Bool=true,session:String?=nil) throws -> DesktopDevice {
            let row:[String:Any]=["feed":feeds[n],"label":"Studio","online":online,"age":1,"session":session ?? sessions[n]]
            return try JSONDecoder().decode(DesktopDevice.self,from:JSONSerialization.data(withJSONObject:row))
        }
        let devices=try [device(0),device(1)]
        let sources:[[String:Any]]=(0..<2).map{index in
            ["source":"mac-"+feeds[index],"total":1001,"running":index==0 ? 250:1,
             "session":sessions[index],"observed":1000] as [String:Any]
        }
        let rows:[[String:Any]]=(0..<250).map{n in
            let source="mac-"+feeds[0]
            return ["source":source,"id":source+"/r"+String(n),"title":"Run","stamp":1,"state":n==249 ? "checking merge":"running"] as [String:Any]
        }
        let rev=String(repeating:"b",count:32)
        let next:[String:Any]=["scope":scope,"revision":rev,"id":rows.last!["id"]!,"stamp":1,"active":1]
        let fixture:[String:Any]=["runs":rows,"sources":sources,"observed":2000,"total":2002,"revision":rev,"hasMore":true,"next":next]
        let page=try LiveIndex.parse(fixture,scope:scope)
        precondition(page.active(devices:devices,elapsed:0)==251)
        precondition(page.active(devices:[devices[1]],elapsed:10)==1)
        let offline=try [device(0,online:false),device(1,online:false)]
        precondition(page.active(devices:offline,elapsed:1)==0)
        precondition(page.active(devices:devices,elapsed:74)==nil)
        let replaced=try [device(0,session:UUID().uuidString.lowercased())]
        precondition(page.active(devices:replaced,elapsed:1)==nil)
        let legacy=try LiveIndex.parse(["runs":[]],scope:scope)
        precondition(legacy.active(devices:devices,elapsed:0)==nil)
        var malformed=fixture
        malformed["total"]=0
        precondition((try? LiveIndex.parse(malformed,scope:scope))==nil)
        precondition((try? LiveIndex.parse(fixture,scope:String(repeating:"e",count:40)))==nil)
        precondition((try? LiveIndex.parse(["runs":[],"reset":true],scope:scope,after:page.next))==nil)
        try recovery(feed:feeds[0])
        print("Activity totals, stale leases, source replacement, scope isolation, task recovery and legacy fallback passed")
    }

    static func recovery(feed:String)throws {
        let reason="Waiting for task registration. Verify the approved workflow on the original desktop."
        let capacity="Ready · waiting for an agent"
        let source="mac-"+feed
        func desktop(_ hold:String,paused:Bool=false,taskPaused:Bool=false,status:String="pending",sibling:String="ready")throws->DesktopActivity {
            let base:[String:Any]=["role":"art","title":"Model","attempts":0,"retries":0]
            var other=base,task=base
            other["id"]="sound"; other["status"]=sibling; other["waitReason"]=capacity
            task["id"]="mesh"; task["status"]=status;task["waitReason"]=hold;task["manualPause"]=taskPaused
            let item:[String:Any]=["id":"one","title":"Demo","gate":"approved","manualPause":paused,"updated":10,"tasks":[other,task]]
            let json:[String:Any]=["v":1,"feed":feed,"items":[item]]
            return try JSONDecoder().decode(DesktopActivity.self,from:JSONSerialization.data(withJSONObject:json))
        }
        func live(_ value:Any?,stamp:Int=10,state:String="approved")throws->LiveRun {
            var row:[String:Any]=["source":source,"id":source+"/one","stamp":stamp,"title":"Demo","state":state]
            row["waitReason"]=value
            return try JSONDecoder().decode(LiveRun.self,from:JSONSerialization.data(withJSONObject:row))
        }
        let full=try desktop(reason),run=full.items[0]
        precondition(run.stateLabel=="Waiting for registration" && run.queueExplanation==reason)
        precondition(!run.failed && !run.canRetry && run.tasks[1].recovery?.message==reason)
        let pause=try desktop(reason,paused:true)
        precondition(pause.items[0].stateLabel=="Paused" && pause.items[0].queueExplanation==nil)
        precondition(pause.items[0].liveNodes[1].displayStatus=="Paused")
        let held=try desktop(reason,taskPaused:true)
        precondition(held.items[0].tasks[1].recovery==nil && held.items[0].queueExplanation==capacity)
        let running=try desktop(reason,sibling:"running").items[0]
        precondition(running.stateLabel=="Running" && running.queueExplanation==reason)
        for status in ["done","cancelled","failed","paused","running","awaiting-review"] {
            let step=try desktop(reason,status:status).items[0].tasks[1]
            precondition(step.recovery==nil && step.publicWait==nil)
        }
        for raw in [reason+" /Users/private","Waiting for /private/log","Ready · secret","private string"] {
            let untrusted=try desktop(raw).items[0]
            let rejected=try live(raw)
            precondition(untrusted.queueExplanation==capacity && untrusted.tasks[1].publicWait==nil && rejected.recovery==nil)
        }
        let clear=try live(NSNull()),legacy=try live(nil),fresh=try live(reason)
        let old=try live(NSNull(),stamp:9)
        let same=DesktopProgress.rows([full],live:[legacy,old])[0].row
        precondition(!legacy.hasWaitProjection && same.recovery?.message==reason)
        let cleared=DesktopProgress.rows([full],live:[clear])[0].row
        precondition(clear.hasWaitProjection && cleared.recovery==nil && cleared.nodes?[1].recovery==nil)
        let waiting=try desktop(capacity)
        precondition(DesktopProgress.rows([waiting],live:[fresh])[0].row.recovery?.message==reason)
        precondition(DesktopProgress.rows([pause],live:[fresh])[0].row.recovery==nil)
        precondition(fresh.honoringPause(pause.items[0]).pauseLabel=="Paused")
        let pausedLive=try live(reason,state:"pausing")
        let frozen=DesktopProgress.rows([full],live:[pausedLive])[0].row
        precondition(frozen.pauseLabel=="Pausing" && frozen.recovery==nil && frozen.nodes?[1].recovery==nil)
        precondition(run.displaying(pausedLive,feed:feed).hold==nil)
        let stalePause=try live(nil,stamp:9,state:"paused")
        precondition(DesktopProgress.rows([full],live:[stalePause])[0].row.recovery?.message==reason)
        let completed=try live(nil,stamp:11,state:"done")
        precondition(DesktopProgress.rows([full],live:[completed])[0].row.recovery==nil)
        if let url=ProcessInfo.processInfo.environment["MAGS_TEST_RECOVERY_PHRASES"] {
            let held=try JSONDecoder().decode([String:String].self,from:Data(contentsOf:URL(fileURLWithPath:url)))
            precondition(!held.isEmpty && held.values.allSatisfy({TaskRecovery($0)?.message==$0}))
        }
    }
}
