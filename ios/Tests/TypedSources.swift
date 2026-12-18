import Foundation

// This test uses serialized service shapes, without a network client, user
// preferences or a project directory. No identifiers come from this computer.
@main struct TypedSources {
    typealias Wire=[String:Any]
    static let scope=String(repeating:"a",count:40)
    static let feed="aeaac012-2601-4261-85ac-743125010001"
    static let other="aeaac012-2601-4261-85ac-743125010002"
    static let session="cf0c3f11-7acb-4a94-9aab-321454125789"
    static let source=WorkflowSource.key(for:feed)
    static let features=["activity","desktop-first","handoff","pause","review","steps"]
    static var desktop:Wire {
        ["v":1,"kind":"desktop","feed":feed,"session":session,"name":"Studio",
         "platform":"windows","installation":String(repeating:"1",count:64),"capabilities":features]
    }
    static func decode<T:Decodable>(_ raw:Wire)throws->T {
        try JSONDecoder().decode(T.self,from:JSONSerialization.data(withJSONObject:raw))
    }
    static func device(_ info:Any?,_ replace:Wire=[:])throws->DesktopDevice {
        var value:Wire=["feed":feed,"session":session,"label":"Studio","age":0,"online":true]
        value["sourceInfo"]=info
        return try decode(value.merging(replace){_,new in new})
    }
    static func inventory(_ info:Any?,key:String=source,active:Int=1)->Wire {
        var value:Wire=["source":key,"session":session,"observed":1000,"total":1,"running":active]
        value["sourceInfo"]=info
        return value
    }
    static func board(_ sources:[Wire])throws->LiveIndex {
        let runs:[Wire]=sources.map { value in
            let key=value["source"] as! String
            return ["id":key+"/r","title":"Run","source":key,"state":value["running"] as! Int==1 ? "running":"done","stamp":1]
        }
        return try LiveIndex.parse(["runs":runs,"hasMore":false,"observed":2000,"revision":String(repeating:"b",count:32),
                                    "sources":sources,"total":runs.count],scope:scope)
    }
    static func main()throws {
        try mixed()
        try replacement()
        try malformed()
        try controls()
        print("Typed and legacy desktop identity, live totals, stale replacements and command gates passed")
    }
    static func mixed()throws {
        let first=try device(desktop),second=try device(nil,["feed":other])
        let key=WorkflowSource.key(for:other)
        let index=try board([inventory(desktop),inventory(nil,key:key),inventory(["v":1,"kind":"cloud"],key:"cloud")])
        precondition(index.origin(source) == .desktop(feed) && index.origin(key) == .desktop(other))
        precondition(index.origin("cloud") == .cloud && index.origin("absent") == .unknown)
        precondition(index.sources![0].name==first.name && first.name.contains("Windows"))
        precondition(first.capabilities==features && second.platformName=="Desktop" && second.capabilities.isEmpty)
        precondition(index.sources![2].name=="Cloud" && first.name != second.name)
        precondition(index.sources![2].platformName=="Cloud")
        precondition(index.active(devices:[first,second],elapsed:0)==2)
        precondition(index.active(devices:[first,second],elapsed:74)==nil)
        precondition(index.active(devices:[first,first],elapsed:0)==nil)
        precondition(index.currentDesktopRuns(devices:[first,second]).map(\.origin)==[.desktop(feed),.desktop(other)])
        let clone=try device(desktop.merging(["feed":other]){_,new in new},["feed":other])
        precondition(clone.name != first.name && clone.platformName==first.platformName)
        for (platform,label) in [("macos","macOS"),("windows","Windows"),("linux","Linux"),("unknown","Desktop")] {
            var value=desktop
            value["platform"]=platform
            value["capabilities"]=["activity"]
            let peer=try device(value)
            precondition(peer.connected && peer.platformName==label && peer.capabilities==["activity"])
        }
        let old=try board([inventory(nil),inventory(nil,key:"cloud")]),legacy=try device(nil)
        precondition(old.active(devices:[legacy],elapsed:0)==1 && old.origin("cloud") == .cloud)
        precondition(old.origin(source) == .desktop(feed) && old.currentDesktopRuns(devices:[legacy]).count==1)
        let noInventory=try LiveIndex.parse(["runs":[["id":source+"/r","source":source,"state":"running","title":"Run","stamp":1]]],scope:scope)
        precondition(noInventory.active(devices:[legacy],elapsed:0)==nil && noInventory.origin(source) == .desktop(feed))
        precondition(noInventory.currentDesktopRuns(devices:[legacy]).count==1)
        precondition(noInventory.currentDesktopRuns(devices:[first]).isEmpty)
        precondition(noInventory.currentDesktopRuns(devices:[]).count==1)
    }
    static func replacement()throws {
        let index=try board([inventory(desktop,active:0)])
        let receipt=LiveBoardRead(page:index,token:nil,checked:Date(),unchanged:false)
        let original=try device(desktop)
        precondition(index.active(devices:[original],elapsed:0)==0 && !receipt.needsPresence([original]))
        for change:Wire in [["session":other],["installation":String(repeating:"2",count:64)],
                            ["platform":"linux"],["name":"Spare"],["capabilities":["activity"]]] {
            var updates:Wire=[:]
            updates["session"]=change["session"]
            updates["label"]=change["name"]
            let replacement=try device(desktop.merging(change){_,new in new},updates)
            precondition(replacement.connected && !index.sources![0].matches(replacement))
            precondition(receipt.needsPresence([replacement]))
            precondition(index.active(devices:[replacement],elapsed:0)==nil)
            precondition(index.currentDesktopRuns(devices:[replacement]).isEmpty)
        }
        let legacy=try device(nil),old=try board([inventory(nil,active:0)])
        precondition(index.active(devices:[legacy],elapsed:0)==nil && old.active(devices:[original],elapsed:0)==nil)
        let offline=try device(nil,["online":false,"session":NSNull()])
        precondition(!offline.connected && !offline.ready && index.currentDesktopRuns(devices:[offline]).isEmpty)
        precondition(receipt.needsPresence([offline]))
    }
    static func malformed()throws {
        let valid=try device(desktop)
        var missing=desktop
        missing["name"]=nil
        var bad:[Any]=[false,NSNull(),[],missing,["v":1,"kind":"cloud"]]
        for change:Wire in [["v":true],["v":2],["kind":"server"],["extra":1],["platform":"win32"],
                            ["installation":String(repeating:"A",count:64)],["feed":other],["session":other],
                            ["name":" Studio"],["name":"\u{feff}Desk"],["name":"Desk\u{2067}"],["name":"Desk\u{0085}"],
                            ["name":String(repeating:"🧑",count:41)],["capabilities":["pause"]],
                            ["capabilities":["activity","activity"]],["capabilities":["activity","review","pause"]],
                            ["capabilities":["activity","anything"]]] {
            bad.append(desktop.merging(change){_,new in new})
        }
        for value in bad {
            let peer=try device(value,["reviewVersion":2,"pauseVersion":1])
            precondition(!peer.sourceValid && !peer.connected && !peer.ready && !peer.supportsReview)
            precondition(peer.name=="Unknown source" && peer.capabilities.isEmpty)
            precondition(peer.platformName=="Unknown source")
            let index=try board([inventory(value,active:0)])
            precondition(index.origin(source) == .unknown && index.sources![0].name=="Unknown source")
            precondition(index.currentDesktopRuns(devices:[valid]).isEmpty && index.active(devices:[valid],elapsed:0)==nil)
        }
        let mislabeled=try device(desktop,["label":"Different"])
        precondition(!mislabeled.sourceValid && !mislabeled.ready)
        for key in ["mac-","mac-no-device","mac-"+feed.uppercased(),"mac-00000000-0000-0000-0000-000000000000",
                    "cloud-old","CLOUD","windows-"+feed,"other"] {
            let index=try board([inventory(nil,key:key)])
            precondition(index.origin(key) == .unknown && index.active(devices:[],elapsed:0)==nil)
            precondition(DesktopProgress.rows([],live:index.runs).isEmpty)
        }
        let masquerading=try board([inventory(desktop,key:"cloud")])
        precondition(masquerading.origin("cloud") == .unknown)
        precondition(DesktopActivity.feedID(from:"Docs/Studio/Desktop/00000000-0000-0000-0000-000000000000.json")==nil)
        precondition(DesktopActivity.feedID(from:"Docs/Studio/Desktop/"+feed+".json")==feed)
        let exact=String(repeating:"🧑",count:40)
        let unicode=try device(desktop.merging(["name":exact]){_,new in new},["label":exact])
        precondition(unicode.connected)
    }
    static func controls()throws {
        let route=DesktopControlIntent.Route(owner:other,project:other,phone:other,scope:scope,feed:feed,session:session)
        let run:DesktopActivity.Run=try decode(["id":"idea-0001","title":"Demo","gate":"approved","tasks":[],"updated":1,
                                                "controlRevision":String(repeating:"7",count:64)])
        let claimed=try device(desktop),actual=try device(desktop,["pauseVersion":1,"reviewVersion":2])
        // The descriptor alone must never turn on review or pause support.
        precondition(claimed.ready && !claimed.supportsReview && actual.supportsReview)
        precondition((try? DesktopControlIntent.make("pause-workflow",route:route,run:run,task:nil,device:claimed))==nil)
        let ticket=try DesktopControlIntent.make("pause-workflow",route:route,run:run,task:nil,device:actual)
        precondition(ticket.canSend(actual,run:run,task:nil))
        let mismatch=try device(desktop,["session":other,"pauseVersion":1])
        precondition(!ticket.canSend(mismatch,run:run,task:nil))
        let invalid=try device(NSNull(),["pauseVersion":1])
        precondition(!ticket.canSend(invalid,run:run,task:nil))
        let old=try device(nil,["pauseVersion":1])
        precondition(ticket.canSend(old,run:run,task:nil))
    }
}
