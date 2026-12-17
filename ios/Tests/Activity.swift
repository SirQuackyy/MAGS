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
        print("Activity totals, stale leases, source replacement, scope isolation and legacy fallback passed")
    }
}
