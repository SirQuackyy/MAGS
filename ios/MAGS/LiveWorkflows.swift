import Foundation

struct LiveMessage: Decodable,Identifiable {
    let seq,stamp:Int64
    let key,role,kind,title,text,task:String
    var id:String { key }
}
struct LivePage: Decodable {
    struct Stream:Decodable,Equatable {
        let scope,run,anchor:String
        let after:Int64
        var query:[String:Any] {["scope":scope,"run":run,"anchor":anchor,"after":after]}
    }
    let runs:[LiveRun]
    let events:[LiveMessage]
    let stream:Stream?
    let reset:Bool?
    var sourceInfo:WorkflowSourceInfo? = nil
    var sourceSession:String? = nil
    var detailPending:Bool? = nil
    var taskPage:LiveTaskPage? = nil
    var taskUnchanged:String? = nil
    var taskGraphPending:Bool? = nil
    var taskGraphUnavailable:Bool? = nil
}

struct LiveTaskPage:Decodable {
    struct Publisher:Decodable,Equatable {
        let scope,feed,session,installation,platform,workflow,state:String
        let stamp:Int64

        func matches(_ context:LiveDetailContext,_ run:LiveRun)->Bool {
            let source=WorkflowSource.key(for:feed)
            return WorkflowSource.isID(feed) && scope==context.scope &&
                source==context.publisher.source && source==run.source &&
                session==context.publisher.session && installation==context.publisher.installation &&
                platform==context.publisher.platform && run.id==context.run && run.id==source+"/"+workflow &&
                state==run.state && stamp==run.stamp
        }
    }
    struct Cursor:Decodable,Equatable {
        let revision:String
        let part:Int
        var query:[String:Any] {["revision":revision,"part":part]}
    }
    let v,total,done,part,offset:Int
    let parent:Publisher
    let revision:String
    let nodes:[LiveNode]
    let next:Cursor?
}

struct TaskPageReply:Decodable {
    let taskPage:LiveTaskPage?
    let taskReset:Bool?
    let taskGraphPending:Bool?
    let taskGraphUnavailable:Bool?
}

struct LiveTaskWindow {
    private(set) var nodes:[LiveNode]=[]
    private(set) var first:LiveTaskPage?
    private(set) var next:LiveTaskPage.Cursor?

    mutating func observe(_ response:LivePage,run:LiveRun?,context:LiveDetailContext)throws {
        guard let run else{self=Self();return}
        if let page=response.taskPage {
            if first?.revision==page.revision {
                try validate(page,run:run,context:context,cursor:nil)
                guard first?.parent==page.parent,first?.total==page.total,first?.done==page.done else{throw Issue.invalid}
                return
            }
            var replacement=Self()
            try replacement.accept(page,run:run,context:context,cursor:nil)
            self=replacement
            return
        }
        if let unchanged=response.taskUnchanged {
            guard let first,unchanged==first.revision,first.parent.matches(context,run) else{throw Issue.stale}
            return
        }
        self=Self()
    }

    mutating func append(_ page:LiveTaskPage,run:LiveRun,context:LiveDetailContext,cursor:LiveTaskPage.Cursor)throws {
        guard next==cursor else{throw Issue.stale}
        try accept(page,run:run,context:context,cursor:cursor)
    }

    private func validate(_ page:LiveTaskPage,run:LiveRun,context:LiveDetailContext,cursor:LiveTaskPage.Cursor?)throws {
        guard page.parent.matches(context,run),page.revision.isDigest,
              page.v==1,(0...8192).contains(page.total),(0...page.total).contains(page.done),
              page.part==(cursor?.part ?? 0),(0..<256).contains(page.part),
              page.offset==(cursor==nil ? 0:nodes.count),
              page.nodes.count<=160,page.offset+page.nodes.count<=page.total,
              !page.nodes.isEmpty || (page.total==0 && page.part==0),
              page.next.map({$0.revision==page.revision && $0.part==page.part+1 && $0.part<256}) != false,
              (page.next==nil)==(page.offset+page.nodes.count==page.total)
        else{throw Issue.invalid}
        if let cursor {
            guard let first,page.revision==cursor.revision,page.revision==first.revision,
                  page.parent==first.parent,page.total==first.total,page.done==first.done else{throw Issue.stale}
        }
    }

    private mutating func accept(_ page:LiveTaskPage,run:LiveRun,context:LiveDetailContext,cursor:LiveTaskPage.Cursor?)throws {
        try validate(page,run:run,context:context,cursor:cursor)
        var ids=Set(nodes.map(\.id))
        guard page.nodes.allSatisfy({node in
            !node.id.isEmpty && ids.insert(node.id).inserted &&
            ["pending","ready","running","awaiting-review","paused","done","failed","cancelled"].contains(node.status)
        }) else{throw Issue.invalid}
        let combined=nodes+page.nodes
        let completed=combined.filter{$0.status=="done"}.count
        guard completed<=page.done,combined.count-completed<=page.total-page.done else{throw Issue.invalid}
        if first==nil {first=page}
        nodes=combined
        next=page.next
    }
}

enum LiveDetailIssue:LocalizedError {
    case unverifiedPublisher
    var errorDescription:String? {
        "This service can’t verify which desktop sent the task details. Update the MAGS service, then refresh."
    }
}

// The cursor is a receipt for a particular event, not a device clock. A
// restore, history eviction or replacement can start a new retained window.
struct LiveTimeline {
    private(set) var run:LiveRun?
    private(set) var messages:[LiveMessage]=[]
    private(set) var stream:LivePage.Stream?
    private(set) var after:Int64=0
    private(set) var unavailable=false
    private(set) var detailPending=false
    private(set) var context:LiveDetailContext?

    mutating func bind(_ next:LiveDetailContext?) {
        guard context != next else{return}
        self=LiveTimeline()
        context=next
    }
    mutating func apply(_ page:LivePage,scope:String,initial:LiveRun,request:LiveDetailContext?=nil)throws {
        guard request==context else{throw Issue.stale}
        if let request {
            guard request.scope==scope,request.run==initial.id,request.publisher.source==initial.source else{throw Issue.stale}
            if !page.runs.isEmpty {
                if request.publisher.installation != nil && page.sourceInfo==nil {throw LiveDetailIssue.unverifiedPublisher}
                guard request.publisher.verifies(info:page.sourceInfo,session:page.sourceSession) else{throw Issue.stale}
            }
        }
        let reset=page.reset==true
        guard page.runs.count<=1,page.events.count<=100,(!reset || page.stream != nil),
              Set(page.events.map(\.key)).count==page.events.count else {throw Issue.invalid}
        let pending=page.detailPending==true
        guard !pending || (page.runs.count==1 && page.runs[0].nodes?.isEmpty==true) else{throw Issue.invalid}
        var next:Int64=reset ? 0:after
        for event in page.events {
            guard !event.key.isEmpty,event.seq>next else {throw Issue.invalid}
            next=event.seq
        }
        if let cursor=page.stream {
            guard cursor.scope==scope,cursor.run==initial.id,cursor.anchor.isDigest,cursor.after==next else {throw Issue.invalid}
        }
        if let fresh=page.runs.first {
            guard fresh.id==initial.id,fresh.source==initial.source else {throw Issue.stale}
            // New service replies are bound to this request and its cursor.
            // A restored source may legitimately have an earlier task stamp.
            if pending || page.stream != nil || fresh.stamp >= (run?.stamp ?? initial.stamp) {run=fresh}
            unavailable=false
        } else {
            guard page.events.isEmpty else {throw Issue.invalid}
            unavailable=true
            run=nil
        }
        detailPending=pending
        if pending || unavailable {
            // Event pages are durable history. Do not attach cached output to
            // a new graph. Reload the retained window after its first detail.
            messages=[];after=0;stream=nil
            return
        }
        if reset {messages=[]}
        if !page.events.isEmpty {
            let keys=Set(page.events.map(\.key))
            messages.removeAll{keys.contains($0.key)}
            messages.append(contentsOf:page.events)
            if messages.count>2000 {messages.removeFirst(messages.count-2000)}
        }
        after=next
        stream=page.stream
    }
}

// Older desktop detail feeds sent at most 160 nodes and no continuation
// marker. Those nodes prove how many loaded tasks finished, never the size
// of the graph. A paged snapshot can instead provide verified global counts.
struct TaskGraphProgress {
    static let legacyLimit=160
    let loaded,done:Int
    let total:Int?
    var showsAll:Bool { total==loaded }
    var label:String {
        if let total {return "\(done) of \(total) complete"}
        return "\(loaded) loaded · \(done) complete"
    }
    var hint:String? {
        if showsAll {return nil}
        if let total {return "Showing \(loaded) of \(total) tasks."}
        return "This preview may omit later tasks."
    }
    init(nodes:[LiveNode],complete:Bool?=nil,total:Int?=nil,done:Int?=nil) {
        loaded=nodes.count
        let visible=nodes.reduce(0){$0+(["done","completed","passed"].contains($1.status) ? 1:0)}
        // Reject inconsistent aggregates, including the case where a page
        // with an unfinished node claims that the entire graph finished.
        if let total,let done,total>=loaded,done>=visible,done<=total,
           total-done>=loaded-visible,complete==nil || complete==(total==loaded) {
            self.total=total
            self.done=done
        } else {
            self.done=visible
            self.total=total==nil && done==nil && (complete ?? (loaded<Self.legacyLimit)) ? loaded:nil
        }
    }
}

extension DesktopActivity.Run {
    var taskListComplete:Bool? {
        if let activity,activity.v==2,let total=activity.total {
            return total==tasks.count && activity.completed==tasks.filter{$0.status=="done"}.count
        }
        // Legacy capped detail cannot represent a graph this large. A
        // revisioned desktop checkpoint comes from the full task query.
        return tasks.count>TaskGraphProgress.legacyLimit && revision?.isDigest==true ? true:nil
    }
}

// Only use a longer checkpoint when the current source was paired by the
// caller and the corresponding tasks agree. Do not combine two revisions or
// manufacture an exact total from a capped detail or a stale graph.
struct TaskGraphPreview {
    let nodes:[LiveNode]
    let progress:TaskGraphProgress

    init(_ row:LiveRun,checkpoint:DesktopActivity.Run?,fallback:[LiveNode]?=nil,pending:Bool=false) {
        if pending {
            nodes=[]
            progress=TaskGraphProgress(nodes:[],complete:false)
            return
        }
        let current=row.nodes ?? []
        var listing=row.visibleNodes(row.nodes ?? fallback ?? [])
        var complete:Bool? = current.isEmpty && !listing.isEmpty ? false:nil
        if let saved=checkpoint,row.origin.feed != nil,row.id==row.source+"/"+saved.id,!saved.tasks.isEmpty {
            let newer=saved.updated>row.stamp || (saved.updated==row.stamp && saved.manualPause==true)
            let same=saved.updated==row.stamp
            let agrees=same && current.count>=TaskGraphProgress.legacyLimit && saved.tasks.count>=current.count && zip(current,saved.tasks).allSatisfy { left,right in
                left.id==right.id && left.status==right.status && left.role==right.role &&
                left.title==right.title && left.deps==(right.deps ?? [])
            }
            if newer || row.nodes==nil || (agrees && saved.revision?.isDigest==true) {
                if newer {listing=saved.liveNodes}
                else if current.count<saved.tasks.count {listing=row.visibleNodes(saved.liveNodes)}
                complete=newer || same ? saved.taskListComplete:false
            }
        }
        nodes=listing
        progress=TaskGraphProgress(nodes:listing,complete:complete)
    }
}

// Presence and activity can arrive in either order, including when a
// replacement process reconnects under the same device ID.
enum WorkflowVisibility:Equatable {
    case current,offline,checking,unavailable
    var hint:String? {
        switch self {
        case .current:return nil
        case .offline:return "Offline"
        case .checking:return "Syncing"
        case .unavailable:return "Status unavailable"
        }
    }
    func label(_ row:LiveRun)->String {
        if self == .current,!row.active,let recovery=row.recovery {return recovery.title}
        let title=row.state.replacingOccurrences(of:"-",with:" ").replacingOccurrences(of:"_",with:" ")
        if self != .current && (row.active || row.registrationHold != nil) {return "Last seen "+title.lowercased()}
        return title.prefix(1).uppercased()+String(title.dropFirst())
    }
}

struct WorkflowSources {
    private var feeds:[String:WorkflowVisibility]=[:]
    private var confirmedActive:Set<String>?
    private var legacyRows:[String:LiveRun]?
    var hasDesktopUpdates:Bool {feeds.values.contains(.current)}
    private var identities:[String:WorkflowSource]=[:]
    private var mismatches=Set<String>()
    init(_ devices:[DesktopDevice],index:LiveIndex?,liveChecked:Date?,deviceCheck:Date?,
         delayed:Bool,deviceError:Bool,now:Date=Date(),polledSessions:[String:String]=[:]) {
        let sources=Dictionary((index?.sources ?? []).map{($0.source,$0)},uniquingKeysWith:{first,_ in first})
        identities=sources.mapValues(\.origin)
        if let index,index.sources==nil {
            legacyRows=Dictionary(index.runs.map{($0.id,$0)},uniquingKeysWith:{first,_ in first})
        }
        let reporting=Set((legacyRows?.values.map(\.source) ?? []))

        if let rows=index?.runs,index?.sources != nil,sources.values.reduce(0,{$0+$1.running})<=250 {
            confirmedActive=Set(rows.filter(\.active).map(\.id))
        }
        let liveAge=liveChecked.map{now.timeIntervalSince($0)} ?? -1
        let deviceAge=deviceCheck.map{now.timeIntervalSince($0)} ?? -1
        for device in devices {
            let source=WorkflowSource.key(for:device.feed)
            if !device.sourceValid || (sources[source].map({!$0.matches(device)}) ?? (device.sourceInfo != nil)) {
                mismatches.insert(source)
            }
            if !device.sourceValid || deviceError || !(0..<75).contains(deviceAge) {feeds[source] = .unavailable;continue}
            if !device.online {feeds[source] = .offline;continue}
            if delayed || device.age<0 || Double(device.age)+deviceAge>=75 {feeds[source] = .unavailable;continue}
            if legacyRows != nil {
                let confirmed=device.sourceInfo==nil && device.session != nil &&
                    polledSessions[device.feed]==device.session && reporting.contains(source) && (0..<75).contains(liveAge)
                feeds[source] = confirmed ? .current:.checking
                continue
            }
            guard let info=sources[source],!mismatches.contains(source),
                  let server=index?.observed,let at=info.observed else {feeds[source] = .checking;continue}
            feeds[source] = at>0 && at<=server && liveAge>=0 && Double(server-at)/1000+liveAge<75 ? .current:.unavailable
        }
    }
    func origin(_ row:LiveRun)->WorkflowSource {
        identities[row.source] ?? row.origin
    }
    func canJoinCheckpoint(_ row:LiveRun)->Bool {
        guard case .desktop = origin(row),!mismatches.contains(row.source) else{return false}
        // A historical checkpoint can still be read with no live inventory.
        // Never attach it to an unpaired live desktop or an unknown source.
        return identities[row.source]==nil || feeds[row.source] != nil
    }
    func icon(_ row:LiveRun)->String {
        switch origin(row) {
        case .cloud:return "icloud"
        case .desktop:return "desktopcomputer"
        case .unknown:return "questionmark.circle"
        }
    }
    func visibility(_ row:LiveRun)->WorkflowVisibility {
        switch origin(row) {
        case .cloud:return .current
        case .unknown:return .unavailable
        case .desktop:break
        }
        let state=feeds[row.source] ?? .unavailable
        if state == .current,let legacyRows {
            guard let current=legacyRows[row.id],current.source==row.source,current.state==row.state,
                  current.active==row.active,current.stamp>=row.stamp else{return .checking}
        }
        if state == .current,row.active,confirmedActive?.contains(row.id)==false {return .checking}
        return state
    }
}

extension DesktopDevice {
    // Advertised protocol support is informational. Existing server flags,
    // leases and receipts remain the only way to enable an action.
    var workflowFeatures:String? {
        guard connected,sourceInfo != nil else{return nil}
        let titles=["desktop-first":"Desktop first","handoff":"Handoff","pause":"Pause and resume",
                    "review":"Reviews","steps":"Workflow steps"]
        let labels=capabilities.compactMap{titles[$0]}
        return labels.isEmpty ? "Activity only" : labels.joined(separator:" · ")
    }
}

// Validate the same active-first, descending stamp, binary ID order as SQLite
// before presenting any newly loaded page. No rejected page changes the list.
struct LiveWorkflowWindow {
    private(set) var runs:[LiveRun]=[]
    private(set) var next:LiveIndex.Cursor?
    private(set) var loaded=false
    private var revision:String?
    private var total:Int?

    @discardableResult mutating func receive(_ page:LiveIndex,after cursor:LiveIndex.Cursor?=nil)throws -> Bool {
        if let cursor {
            guard cursor==next,cursor.revision==revision,page.revision==revision,page.total==total else {throw Issue.stale}
        } else if loaded,let key=page.revision,key==revision {return false}
        let existing=cursor==nil ? []:runs
        if let total=page.total {
            guard page.runs.count==min(250,total-existing.count),
                  (existing.count+page.runs.count<total)==(page.next != nil) else {throw Issue.invalid}
            var previous=existing.last
            var ids=Set(existing.map(\.id))
            for row in page.runs {
                guard ids.insert(row.id).inserted else {throw Issue.invalid}
                if let prev=previous {
                    let ordered=prev.active != row.active ? prev.active :
                        prev.stamp != row.stamp ? prev.stamp>row.stamp : prev.id.utf8.lexicographicallyPrecedes(row.id.utf8)
                    guard ordered else {throw Issue.invalid}
                }
                previous=row
            }
        }
        runs=existing+page.runs
        next=page.next
        loaded=true
        total=page.total
        revision=page.revision
        return true
    }
}

// Classify after reconciling the checkpoint and live activity. Filters are
// exclusive, so a run cannot resurface as its original job in another tab.
enum RunGroup: String, CaseIterable {
    case active="Active", review="Review", issues="Issues", history="History"
    var heading:String {
        switch self {
        case .active:return "In progress"
        case .review:return "Needs review"
        case .issues:return "Needs attention"
        case .history:return "Finished"
        }
    }
    static func classify(_ state:String)->Self {
        let label=state.lowercased().replacingOccurrences(of:"-",with:" ").replacingOccurrences(of:"_",with:" ")
        switch label {
        case "merged","done","completed","complete","tasks complete","applied","discarded","cancelled","canceled","rejected","closed","reverted","merge reverted","succeeded","finished":
            return .history
        case "paused","pausing","uncertain","interrupted","error","stopped":
            return .issues
        case "awaiting approval","ready to merge","review","review assets","awaiting review","awaiting asset review","ready for review","needs approval":
            return .review
        default:
            if label.contains("block") || label.contains("fail") || label=="merge needs review" {return .issues}
            return .active
        }
    }
}

struct RunEntry:Identifiable {
    enum Source {
        case desktop(DesktopProgress, DesktopActivity.Run?)
        case cloud(WorkspaceWorkflow)
        case job(Job)
        case stream(LiveRun)
    }
    let id:String
    let group:RunGroup
    let source:Source
    let stream:LiveRun?
    var title:String {
        switch source {
        case .desktop(let item,_):return item.row.title
        case .cloud(let flow):return flow.value.blueprint.title
        case .job(let job):return job.title
        case .stream(let run):return run.title
        }
    }
    var status:String {
        switch source {
        case .desktop(let item,let saved):
            if let saved,item.row.stamp==saved.updated,saved.gate=="planning-failed",item.row.state=="failed" {return "Planning failed"}
            if item.row.state=="approved",let saved,saved.gate=="approved",!saved.allDone,
               saved.tasks.contains(where:{$0.status=="pending" || $0.status=="ready"}) {
                return saved.stateLabel
            }
            return Self.readable(item.row.state)
        case .cloud(let flow):return flow.value.stateLabel
        case .job(let job):return job.statusLabel
        case .stream(let run):return Self.readable(run.state)
        }
    }
    private static func readable(_ value:String)->String {
        let state=value.replacingOccurrences(of:"-",with:" ").replacingOccurrences(of:"_",with:" ")
        if state=="awaiting approval" {return "Plan ready"}
        if state=="waiting for codex" {return "Waiting for Codex"}
        return state.prefix(1).uppercased()+state.dropFirst()
    }
    func matches(_ query:String,device:String)->Bool {
        if query.isEmpty {return true}
        var fields=[title,status,device,id,group.rawValue]
        switch source {
        case .desktop(let row,_):fields.append(row.row.state)
        case .cloud(let flow):fields.append(flow.value.gate)
        case .job(let job):fields += [job.target?.tool ?? "",job.target?.discipline ?? "",job.target?.role ?? "",job.reason ?? ""]
        case .stream:break
        }
        let text=fields.joined(separator:" ")
        return query.split(whereSeparator:\.isWhitespace).allSatisfy{text.localizedCaseInsensitiveContains(String($0))}
    }

    static func entries(desktops:[DesktopActivity],flows:[WorkspaceWorkflow],jobs:[Job],live:[LiveRun])->[Self] {
        var saved=[String:DesktopActivity.Run]()
        for device in desktops {
            for item in device.items {saved["mac-"+device.feed+"/"+item.id]=item}
        }
        var rows=DesktopProgress.rows(desktops,live:live).map { item in
            Self(id:item.id,group:.classify(item.row.state),source:.desktop(item,saved[item.id]),stream:nil)
        }
        let streams=Dictionary(live.filter{!$0.source.hasPrefix("mac-")}.map{($0.id,$0)},uniquingKeysWith:{first,_ in first})
        var seen=Set<String>()
        for flow in flows {
            let id="cloud/"+flow.id
            guard seen.insert(id).inserted else{continue}
            let gate=flow.value.gate
            let group:RunGroup
            if gate=="failed" || gate=="merge-needs-review" {group = .issues}
            else if flow.value.needsReview {group = .review}
            else if flow.removable {group = .history}
            else {group = .classify(gate)}
            rows.append(Self(id:id,group:group,source:.cloud(flow),stream:streams[id]))
        }
        for job in jobs {
            let id="cloud/"+job.id
            guard seen.insert(id).inserted else{continue}
            let group:RunGroup
            if let recovery=job.recovery {group=recovery.pending ? .review:.history}
            else if job.needsAttention {group = .issues}
            else {group = .classify(job.state)}
            rows.append(Self(id:id,group:group,source:.job(job),stream:streams[id]))
        }
        for run in live where !run.source.hasPrefix("mac-") && seen.insert(run.id).inserted {
            rows.append(Self(id:run.id,group:.classify(run.state),source:.stream(run),stream:nil))
        }
        return rows
    }
}

#if !ACTIVITY_REDUCER_TEST || COMPANION_TEST
extension Studio {
    var workflowSources:WorkflowSources {
        WorkflowSources(devices,index:liveIndex,liveChecked:liveChecked,deviceCheck:deviceCheck,delayed:liveDelayed,deviceError:deviceError,polledSessions:polledSessions)
    }
}

#endif

#if !ACTIVITY_REDUCER_TEST
import SwiftUI

private func feed(_ studio:Studio,_ scope:String,run:String,after:Int64,cursor:LivePage.Stream?,taskRevision:String?=nil,taskPages:Bool=false) async throws -> LivePage {
    guard await studio.space?.scope==scope else { throw Issue.stale }
    var query:[String:Any]=["action":"live","run":run,"after":after]
    if let cursor { query["cursor"]=cursor.query }
    if taskPages {
        query["taskPages"]=1
        if let taskRevision {query["taskRevision"]=taskRevision}
    }
    let row=try await studio.client().repository(scope:scope,query:query)
    return try JSONDecoder().decode(LivePage.self,from:JSONSerialization.data(withJSONObject:row))
}

struct RunningStrip:View {
    @EnvironmentObject var studio:Studio
    var showRows=true
    var body:some View {
        let runs=studio.runningDesktops
        let sources=studio.workflowSources
        let loaded=studio.liveDesktop != nil || studio.verifiedReviews != nil
        VStack(alignment:.leading,spacing:8) {
            if let limit=studio.limitMessage {
                Label(limit,systemImage:"icloud.slash").font(.footnote).foregroundStyle(.orange)
            }
            if !loaded {
                Label(studio.liveFailure ?? "Checking desktop workflows…",systemImage:"desktopcomputer")
                    .foregroundStyle(Color.quiet)
            } else {
                let confirmed=studio.confirmedDesktopCount
                let delayed=confirmed==nil && !studio.hasMacUpdates
                let offline=runs.filter{!studio.onlineFeeds.contains($0.feed)}.count
                HStack {
                    Label(delayed ? "Last known" : "Running",systemImage:delayed ? "clock" : "waveform")
                        .font(.subheadline.bold()).foregroundStyle(delayed ? Color.orange : Color.signal)
                    Spacer()
                    Text((confirmed.map{"\($0) on desktop"} ?? (delayed ? "Desktop pending" : "\(runs.filter{studio.hasUpdate(for:$0)}.count) reported on Mac"))+" · \(studio.cloudRunning) in cloud").monospacedDigit().font(.footnote)
                }
                if delayed {
                    Text(studio.liveFailure ?? (studio.deviceError ? "Desktop connection unavailable" : "Waiting for current desktop status"))
                        .font(.caption).foregroundStyle(.orange)
                }
                if let confirmed,confirmed>runs.count-offline {
                    NavigationLink("See all \(confirmed) active runs") { RunsHome(initial:.active) }.font(.caption)
                }
                if offline>0 && !delayed {
                    Text("\(offline) last seen running on offline desktops").font(.caption).foregroundStyle(Color.quiet)
                }
                if showRows {
                    ForEach(runs) { progress in
                        NavigationLink { LiveRunView(initial:progress.row) } label: {
                            HStack {
                                Image(systemName:"desktopcomputer").foregroundStyle(Color.linkBlue)
                                VStack(alignment:.leading,spacing:3) {
                                    Text(progress.row.title).font(.subheadline.weight(.medium)).lineLimit(2)
                                    let status=sources.visibility(progress.row)
                                    Text(studio.desktopName(progress.feed)+" · "+status.label(progress.row))
                                        .font(.caption).foregroundStyle(Color.quiet)
                                    if status == .current,let hold=progress.row.recovery {
                                        RecoveryNotice(hold:hold)
                                    }
                                }
                                Spacer()
                                Image(systemName:"chevron.right").font(.caption).foregroundStyle(Color.quiet)
                            }.frame(minHeight:44).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                    }
                }
            }
        }.frame(maxWidth:.infinity,alignment:.leading).padding(.vertical,5)
    }
}

struct LiveWorkflows:View {
    @EnvironmentObject var studio:Studio
    @Environment(\.scenePhase) private var phase
    @State private var window=LiveWorkflowWindow()
    @State private var note:String?
    private var runs:[LiveRun] {window.runs}
    private var loaded:Bool {window.loaded}
    private var next:LiveIndex.Cursor? {window.next}
    @State private var loading=false
    @State private var generation=UUID()

    private func show(_ page:LiveIndex) {
        do {
            guard try window.receive(page) else {return}
            generation=UUID()
            loading=false
            note=nil
        } catch {note=error.localizedDescription}
    }

    private func more() async {
        guard let cursor=next,let scope=studio.space?.scope,cursor.scope==scope,!loading else{return}
        let token=generation
        loading=true
        defer {if token==generation {loading=false}}
        do {
            let raw=try await studio.client().repository(scope:scope,query:["action":"live","cursor":cursor.query])
            let page=try LiveIndex.parse(raw,scope:scope,after:cursor)
            guard !Task.isCancelled,studio.space?.scope==scope,generation==token,next==cursor else{return}
            try window.receive(page,after:cursor)
            note=nil
        } catch Issue.stale {
            if generation==token,studio.space?.scope==scope {
                note="Activity changed. Refreshing the list…"
                await studio.pollWorkflows()
            }
        } catch {
            if generation==token {note=error.localizedDescription}
        }
    }
    var body:some View {
        List {
            let sources=studio.workflowSources
            if let note=note ?? studio.liveFailure { Text(note).foregroundStyle(.orange) }
            if !loaded && studio.liveFailure==nil {ProgressView("Checking workflows…")}
            if loaded && runs.isEmpty {
                if studio.confirmedDesktopCount==0 {
                    ContentUnavailableView("No activity yet",systemImage:"point.3.connected.trianglepath.dotted",description:Text("Start a task or connect a desktop with workflows."))
                } else {
                    Label("Waiting for current desktop activity",systemImage:"clock").foregroundStyle(.secondary)
                }
            }
            ForEach(runs.filter { row in
                !(studio.verifiedReviews?.desktop.contains(where:{ feed in
                    sources.canJoinCheckpoint(row) && feed.removed?.contains(where:{WorkflowSource.key(for:feed.feed)+"/"+$0==row.id})==true
                }) ?? false)
            }){ run in
                NavigationLink { LiveRunView(initial:run) } label:{
                    VStack(alignment:.leading){
                        Text(run.title)
                        let status=sources.visibility(run)
                        Text(studio.originName(run.source)+" · "+status.label(run)+(status.hint.map{" · "+$0} ?? ""))
                            .font(.caption).foregroundStyle(status == .current ? Color.secondary:Color.orange)
                        if status == .current,let hold=run.recovery { RecoveryNotice(hold:hold) }
                    }
                }
            }
            if next != nil {
                Button {Task {await more()}} label:{
                    if loading {ProgressView()} else {Label("Load older workflows",systemImage:"arrow.down.circle")}
                }.disabled(loading)
            }
        }.navigationTitle("Live workflows")
        .onReceive(studio.$liveIndex) {page in
            if let page {show(page)}
            else {generation=UUID();window=LiveWorkflowWindow();note=nil;loading=false}
        }
        .refreshable {await studio.pollDesktops();await studio.pollWorkflows()}
        .task(id:(studio.space?.scope ?? "")+String(phase == .active)){
            guard studio.space != nil,phase == .active,studio.liveIndex==nil else {return}
            await studio.pollWorkflows()
        }
    }
}
struct LiveRunView:View {
    private struct RefreshKey:Equatable {
        let context:LiveDetailContext?
        let network:UUID
    }
    @EnvironmentObject var studio:Studio
    @Environment(\.scenePhase) private var phase
    let initial:LiveRun
    var additional:AnyView? = nil
    private var requestContext:LiveDetailContext? {studio.detailContext(initial)}
    @State private var opened:LiveDetailContext?
    private var canUseInitialDetails:Bool {
        guard let opened,opened==requestContext,timeline.context==opened else{return false}
        if opened.epoch != nil && timeline.run==nil {return false}
        return !timeline.detailPending && !timeline.unavailable && !studio.detachedCheckpoint(initial)
    }
    private var displayedRun:LiveRun {
        if let run {return run.honoringPause(checkpoint?.workflow)}
        if canUseInitialDetails {return initial.honoringPause(checkpoint?.workflow)}
        return LiveRun(id:initial.id,title:"Workflow",state:"syncing",source:initial.source,stamp:initial.stamp,nodes:nil)
    }
    private var waitingForDetails:Bool {timeline.detailPending || (run==nil && !canUseInitialDetails)}
    private var preview:TaskGraphPreview {
        TaskGraphPreview(run ?? displayedRun,checkpoint:checkpoint?.workflow,
                         fallback:canUseInitialDetails ? initial.nodes:nil,pending:waitingForDetails)
    }
    private var displayed:[LiveMessage] {
        guard timeline.context != nil,timeline.context==requestContext,!timeline.detailPending else{return []}
        return timeline.messages.filter{selected==nil || $0.task==selected}
    }
    private var checkpoint:(feed:String,workflow:DesktopActivity.Run)? {
        let sources=studio.workflowSources
        guard !timeline.detailPending,canUseInitialDetails,sources.canJoinCheckpoint(initial),let feed=sources.origin(initial).feed else{return nil}
        guard let saved=studio.verifiedReviews?.desktop.first(where:{$0.feed==feed})?.items.first(where:{initial.source+"/"+$0.id==initial.id}) else{return nil}
        return (feed,saved)
    }
    @State private var timeline=LiveTimeline()
    @State private var detailRetry:(context:LiveDetailContext,until:ContinuousClock.Instant)?
    @State private var taskWindow=LiveTaskWindow()
    @State private var loadingTaskPage=false
    @State private var taskPageRequest:UUID?
    @State private var graphNote:String?

    private func loadMoreTasks() async {
        guard !loadingTaskPage,let context=requestContext,context==timeline.context,
              let cursor=taskWindow.next,context.publisher.installation != nil else{return}
        let request=UUID()
        taskPageRequest=request
        loadingTaskPage=true
        graphNote=nil
        defer {
            if taskPageRequest==request {loadingTaskPage=false;taskPageRequest=nil}
        }
        do {
            let row=try await studio.client().repository(scope:context.scope,
                query:["action":"live","run":context.run,"taskPages":1,"taskCursor":cursor.query])
            let reply=try JSONDecoder().decode(TaskPageReply.self,from:JSONSerialization.data(withJSONObject:row))
            guard taskPageRequest==request,requestContext==context,phase == .active,let run,
                  taskWindow.next==cursor else{return}
            if reply.taskReset==true {
                taskWindow=LiveTaskWindow()
                graphNote="The workflow changed. Its latest tasks will appear after the next refresh."
            } else if let page=reply.taskPage {
                try taskWindow.append(page,run:run,context:context,cursor:cursor)
            } else {
                graphNote="The next task page is unavailable. You can retry."
            }
        } catch {
            guard taskPageRequest==request,requestContext==context,!Task.isCancelled else{return}
            graphNote=error.localizedDescription
        }
    }
    private var run:LiveRun? {
        guard timeline.context != nil,timeline.context==requestContext else{return nil}
        return timeline.run
    }
    @State private var selected:String?
    @State private var mode=UserDefaults.standard.object(forKey:PhoneView.graph) as? Bool == false ? 1:0
    @State private var note:String?
    @State private var showTimeline=false
    var body:some View {
        let graph=preview
        let currentGraph=requestContext==timeline.context ? taskWindow.first:nil
        let nodes=currentGraph==nil ? graph.nodes:taskWindow.nodes
        let progress=currentGraph.map{TaskGraphProgress(nodes:nodes,total:$0.total,done:$0.done)} ?? graph.progress
        List {
            Section {
                HStack {
                    let row=displayedRun
                    let visibility=studio.workflowSources.visibility(row)
                    StageLabel(title:timeline.unavailable ? "Unavailable":visibility.label(row))
                    Spacer()
                    Label(studio.originName(initial.source),systemImage:studio.workflowSources.icon(initial))
                        .font(.subheadline).foregroundStyle(Color.quiet).multilineTextAlignment(.trailing)
                }
                if !timeline.unavailable,!waitingForDetails,let hold=displayedRun.recovery,
                   studio.workflowSources.visibility(displayedRun) == .current,
                   !nodes.contains(where:{$0.recovery==hold}) {
                    RecoveryNotice(hold:hold)
                }
                EditorStrip(labels:["Graph","Activity","Changes"],index:$mode).listRowInsets(EdgeInsets())
                if let note { Text(note).foregroundStyle(.orange) }
            }
            if mode==0,let saved=checkpoint,let scope=studio.space?.scope,
               let plan=saved.workflow.plan,saved.workflow.gate=="awaiting-approval" {
                DesktopReview(run:saved.workflow,plan:plan,feed:saved.feed,scope:scope)
                    .id(saved.workflow.review.map{Data($0.utf8).digest} ?? saved.workflow.id)
            }
            if waitingForDetails && currentGraph==nil {
                Section {
                    Label("Waiting for current task details",systemImage:"arrow.triangle.2.circlepath")
                    Text("This view refreshes automatically when the desktop sends its latest update.")
                        .foregroundStyle(.secondary).font(.callout)
                }
            } else if mode==0 && nodes.isEmpty {
                Section("Task graph") {
                    Label(run==nil && note==nil ? "Checking for tasks…" : "No task graph recorded",systemImage:"point.3.connected.trianglepath.dotted")
                    Text("Planning and agent messages appear in Activity as they arrive.").foregroundStyle(.secondary).font(.callout)
                }
            }
            if !nodes.isEmpty,mode != 2 {
                if mode==0 {
                    Section {
                        if currentGraph != nil {
                            ForEach(nodes) { node in
                                Button {
                                    selected=node.id
                                } label: {
                                    HStack {
                                        Text(node.title)
                                        Spacer()
                                        Text(node.displayStatus).font(.caption).foregroundStyle(.secondary)
                                    }.frame(minHeight:44)
                                }
                            }
                            if taskWindow.next != nil {
                                Button(loadingTaskPage ? "Loading tasks…" : "Load more tasks") {
                                    Task {await loadMoreTasks()}
                                }.disabled(loadingTaskPage)
                            }
                            if let graphNote {Text(graphNote).font(.callout).foregroundStyle(.secondary)}
                        } else {
                            TaskGraph(nodes:nodes,selection:$selected).listRowInsets(EdgeInsets())
                        }
                        ForEach(nodes.filter{$0.recovery != nil}) { node in
                            if let hold=node.recovery {
                                VStack(alignment:.leading,spacing:4) {
                                    Text(node.title).font(.subheadline.weight(.medium))
                                    RecoveryNotice(hold:hold)
                                }
                            }
                        }
                        ForEach(currentGraph==nil ? nodes.filter{$0.status=="running" || $0.status=="failed"}:[]) { node in
                            Button {selected=node.id} label:{
                                Label(node.title,systemImage:node.status=="running" ? "waveform":"exclamationmark.triangle").frame(minHeight:44,alignment:.leading)
                            }
                        }
                    } header:{Text("Tasks · "+progress.label)}
                      footer:{
                        if let hint=progress.hint { Text(hint) }
                        Text("Select a task to see its dependencies, latest result and output.")
                    }
                }
                if let node=nodes.first(where:{$0.id==selected}) {
                    Section(node.title){
                        Text(node.role+" · "+node.displayStatus)
                        if let hold=node.recovery {RecoveryNotice(hold:hold)}
                        if let context=requestContext,context==timeline.context,
                           let feed=initial.origin.feed, let idea=context.run.split(separator:"/").last {
                            TaskExecutionCheck(studio:studio,scope:context.scope,feed:feed,idea:String(idea),task:node.id,liveContext:context)
                                .id(node.id)
                        }
                        if !node.deps.isEmpty { Text("Depends on "+node.deps.joined(separator:", ")) }
                        if let saved=checkpoint,let step=saved.workflow.tasks.first(where:{$0.id==node.id}) {
                            if let brief=step.brief,!brief.isEmpty {Text(brief).textSelection(.enabled)}
                            Text("Attempts \(step.attempts) · Retries \(step.retries)").font(.caption)
                            DesktopWorkflowControl(run:saved.workflow,feed:saved.feed,task:step)
                            if node.status=="running", studio.workflowSources.visibility(displayedRun) == .current {
                                TaskMessageComposer(feed:saved.feed,run:saved.workflow,node:node).id(node.id)
                            }
                        }
                        if let text=node.summary,!text.isEmpty {TaskReport(node:node)}
                        else {Text("No result recorded yet.").foregroundStyle(.secondary)}
                        if mode==0 {Button("Open task activity"){mode=1}}
                        Button("Show all activity"){selected=nil;mode=1}
                    }
                }
            }
            if mode==1 {
                Section("Agent output and tool activity") {
                    HStack {
                        Menu {
                            Button("All tasks"){selected=nil}
                            ForEach(nodes){item in Button(item.title){selected=item.id}}
                        } label:{Label(nodes.first{$0.id==selected}?.title ?? "All tasks",systemImage:"line.3.horizontal.decrease")}
                        Spacer()
                        Button(showTimeline ? "Conversation":"Timeline"){showTimeline.toggle()}
                    }.buttonStyle(.borderless)
                    if !waitingForDetails && displayed.isEmpty {
                        Text(selected==nil ? "Waiting for the next agent update…" : "No messages recorded for this task.")
                            .foregroundStyle(.secondary)
                    }
                    ForEach(displayed.reversed()){item in
                        LiveEventRow(item:item,timeline:showTimeline){mode=2}
                    }
                }
            }
            if mode==2 {
                if let saved=checkpoint,let scope=studio.space?.scope {
                    Section {
                        NavigationLink {
                            if let additional {additional}
                            else {DesktopRunDetails(initial:saved.workflow,feedID:saved.feed,scope:scope)}
                        } label:{Label("Run details and actions",systemImage:"slider.horizontal.3")}
                    }
                    if saved.workflow.showsMergeChecks {
                        WorkflowMergeChecks(run:saved.workflow,feed:saved.feed,scope:scope,embedded:true)
                    }
                }
                Section("Changed files") {
                    let touched=displayed.filter{$0.kind=="file-change"}
                    if touched.isEmpty && !waitingForDetails {
                        Text("No file changes reported yet.").foregroundStyle(.secondary)
                    }
                    ForEach(touched){item in
                        Label(item.title,systemImage:"doc.text").textSelection(.enabled)
                    }
                    if let scope=studio.space?.scope,requestContext==timeline.context {
                        NavigationLink {RepositoryPanel(scope:scope,initialView:"compare")} label:{Label("Compare project branches",systemImage:"arrow.triangle.branch")}
                    }
                }
            }
        }.navigationTitle(displayedRun.title).navigationBarTitleDisplayMode(.inline)
        .scrollContentBackground(.hidden).background(Color.ink)
        .onChange(of:nodes.map(\.id)) {_,ids in
            if let selected,!ids.contains(selected) { self.selected=nil }
        }
        .task(id:RefreshKey(context:phase == .active ? requestContext:nil,network:studio.networkEpoch)){
            let link=phase == .active ? requestContext:nil
            if timeline.context != link {
                timeline.bind(link)
                taskWindow=LiveTaskWindow()
                taskPageRequest=nil;loadingTaskPage=false;graphNote=nil
                selected=nil;note=nil
            }
            guard let link else{return}
            if var previous=opened {
                previous.foreground=link.foreground
                if previous==link {opened=link}
            } else {opened=link}
            let scope=link.scope
            repeat{
                // Replacing the polling task must not bypass a service limit.
                if let retry=detailRetry,retry.context==link {
                    do {try await Task.sleep(until:retry.until,clock:.continuous)} catch {return}
                    guard !Task.isCancelled,requestContext==link,phase == .active else{return}
                }
                detailRetry=nil
                var full=false
                do {
                    let requestedRevision=taskWindow.first?.revision
                    let page=try await feed(studio,scope,run:initial.id,after:timeline.after,cursor:timeline.stream,
                                            taskRevision:requestedRevision,taskPages:link.publisher.installation != nil)
                    try Task.checkCancellation()
                    guard requestContext==link,phase == .active else{return}
                    try timeline.apply(page,scope:scope,initial:initial,request:link)
                    // An in-flight continuation can reset the graph while
                    // this timeline request is waiting for its response.
                    if page.taskUnchanged==nil || requestedRevision==taskWindow.first?.revision {
                        do {
                            try taskWindow.observe(page,run:timeline.run,context:link)
                        } catch {
                            taskWindow=LiveTaskWindow()
                            graphNote="The full task list could not be verified. Showing the current preview."
                        }
                    }
                    full=page.events.count==100 && !timeline.detailPending
                    note=timeline.unavailable ? "No current activity record for this workflow.":nil
                } catch {
                    guard !Task.isCancelled,requestContext==link,phase == .active else{return}
                    switch error {
                    case Issue.server(429),Issue.dailyLimit:
                        detailRetry=(link,.now.advanced(by:.seconds(60)))
                    case Issue.account,Issue.server(401),Issue.server(403):
                        detailRetry=(link,.now.advanced(by:.seconds(30)))
                    default:break
                    }
                    if error is LiveDetailIssue {
                        timeline.bind(nil);timeline.bind(link)
                        taskWindow=LiveTaskWindow()
                        taskPageRequest=nil;loadingTaskPage=false;graphNote=nil
                        selected=nil;opened=nil
                    } else if case Issue.stale=error {
                        timeline.bind(nil);timeline.bind(link)
                        taskWindow=LiveTaskWindow()
                        taskPageRequest=nil;loadingTaskPage=false;graphNote=nil
                        selected=nil;opened=nil
                        await studio.pollWorkflows()
                        guard !Task.isCancelled,requestContext==link else{return}
                    }
                    note=error.localizedDescription
                }
                if !full {try? await Task.sleep(for:.seconds(note==nil ? 3:10))}
            }while !Task.isCancelled
        }
    }

}

extension LiveNode {
    var isJournalConflict: Bool {
        guard let text=summary else {return false}
        return text.contains("merge conflict pulling ") && text.contains(": .gamedev-agent/")
            && text.contains("/MEMORY.md. Both branches preserved.")
    }
}

/// A running task may still carry its last failed attempt until the worker
/// finishes. Keep the history accessible without presenting stale instructions.
struct TaskExecutionCheck: View {
    @ObservedObject var studio: Studio
    let scope: String
    let feed: String
    let idea: String
    let task: String
    var liveContext: LiveDetailContext?
    private var binding: [String] {
        [scope,feed,idea,task,studio.foregroundEpoch.uuidString]
    }
    @State private var request: UUID?
    @State private var message: String?

    var body: some View {
        VStack(alignment:.leading,spacing:8) {
            Button(request == nil ? "Check execution record" : "Checking execution…") {
                message=nil
                request=UUID()
            }.disabled(request != nil)
            if let message {
                Text(message).font(.callout).foregroundStyle(.secondary)
            }
        }
        .onChange(of:binding) {_,_ in request=nil; message=nil}
        .onChange(of:liveContext) {_,_ in request=nil; message=nil}
        .task(id:request) {
            if let id=request { await read(id) }
        }
    }

    private struct Execution: Decodable {
        let state: String
        let attempt: UInt32?
    }

    private func read(_ id: UUID) async {
        defer { if request==id { request=nil } }
        do {
            let row=try await studio.taskExecution(scope:scope,feed:feed,idea:idea,task:task)
            let record=try JSONDecoder().decode(Execution.self,from:JSONSerialization.data(withJSONObject:row))
            try Task.checkCancellation()
            guard request==id else { return }
            if record.state=="unavailable" {
                message="No cloud execution receipt is available for this task."
                return
            }
            guard record.attempt != nil else { throw Issue.invalid }
            switch record.state {
            case "outcome-pending":
                message="A desktop received permission to run this task. The cloud is still waiting for its outcome. Reconnect the original desktop to recover its result."
            case "repair-needed":
                message="The check found a problem in the task’s output. The original attempt is saved while MAGS waits for a verified repair."
            case "quarantined":
                message="An operator closed this attempt after verifying it stopped and reconciling its results and effects. This attempt is closed without a retry."
            case "done": message="The cloud recorded a completion receipt for this task."
            case "cancelled": message="The cloud recorded a cancellation."
            case "unstarted": message="The cloud recorded this attempt as unstarted."
            case "retryable": message="The cloud recorded that this attempt ended and is eligible for a retry when workflow checks clear."
            default: throw Issue.invalid
            }
        } catch {
            guard !Task.isCancelled,request==id else { return }
            message="Couldn’t verify the execution record. Try again after refreshing the workflow."
        }
    }
}

struct TaskReport: View {
    @State private var showLog=UserDefaults.standard.bool(forKey:PhoneView.expanded)
    let node:LiveNode
    var body: some View {
        let text=node.summary ?? ""
        let prior=["running","pending","ready"].contains(node.status) &&
            (node.isJournalConflict || text.contains("recorded failure(s)")) &&
            !text.hasPrefix("Waiting for ")
        VStack(alignment:.leading,spacing:8) {
            if prior {
                Label(node.status=="running" ? "Retry in progress" : "Queued for another attempt",systemImage:"arrow.clockwise")
                    .font(.headline)
                DisclosureGroup("Previous attempt",isExpanded:$showLog) { Text(text).textSelection(.enabled) }
            } else if node.isJournalConflict && ["failed","blocked"].contains(node.status) {
                Label("Project notes need review",systemImage:"doc.on.doc").font(.headline)
                Text("Two branches added or changed notes in the same journal. Both branches are safe. The worker stopped before starting this step.")
                Text("The desktop checks whether it can keep both sets of notes. If it cannot, review the conflicting entries on that desktop before retrying.").foregroundStyle(.secondary)
                DisclosureGroup("Full diagnostic",isExpanded:$showLog) { Text(text).textSelection(.enabled) }
            } else {
                Text(text).textSelection(.enabled)
            }
        }.font(.callout).fixedSize(horizontal:false,vertical:true)
    }
}

struct RecoveryNotice:View {
    let hold:TaskRecovery
    var body:some View {
        Label(hold.message,systemImage:"clock.arrow.circlepath")
            .font(.callout).foregroundStyle(Color.orange)
            .fixedSize(horizontal:false,vertical:true)
    }
}

struct StoredTaskGraph: View {
    let nodes: [LiveNode]
    @State private var selection: String?
    var body: some View {
        Section("Task graph") {
            TaskGraph(nodes: nodes, selection: $selection).listRowInsets(EdgeInsets())
            if let node = nodes.first(where: { $0.id == selection }) {
                Text(node.title).font(.headline)
                Text(node.role + " · " + node.displayStatus).font(.caption)
                if let hold=node.recovery {RecoveryNotice(hold:hold)}
                if !node.deps.isEmpty { Text("Depends on " + node.deps.joined(separator: ", ")) }
                if let summary = node.summary, !summary.isEmpty { TaskReport(node:node) }
            }
        }
    }
}

/// Lay out parallel work in one row, with dependencies flowing downward.
/// Unknown dependencies remain visible in the inspector. Cycles share a final row.
struct WorkflowLayers {
    let positions:[String:(column:Int,row:Int)]
    let widths:[Int]
    init(_ nodes:[LiveNode]) {
        let ids=Set(nodes.map(\.id))
        var depth=[String:Int]()
        var remaining=nodes
        while !remaining.isEmpty {
            let before=remaining.count
            remaining.removeAll { node in
                guard node.deps.allSatisfy({ !ids.contains($0) || depth[$0] != nil }) else {return false}
                depth[node.id]=(node.deps.compactMap{depth[$0]}.max() ?? -1)+1
                return true
            }
            if before==remaining.count {break}
        }
        let last=(depth.values.max() ?? -1)+1
        var widths=[Int](repeating:0,count:max(1,last+(remaining.isEmpty ? 0:1)))
        var positions=[String:(column:Int,row:Int)]()
        for node in nodes {
            let row=depth[node.id] ?? last
            positions[node.id]=(widths[row],row)
            widths[row]+=1
        }
        self.positions=positions
        self.widths=widths
    }
}

struct TaskGraph:View {
    let nodes:[LiveNode]
    @Binding var selection:String?
    @Environment(\.dynamicTypeSize) private var size
    private func color(_ status:String)->Color {
        switch status {
        case "done","passed","completed":return .signal
        case "failed","cancelled","blocked":return .orange
        case "running","in_progress":return .linkBlue
        default:return .quiet
        }
    }
    private func nodeButton(_ node:LiveNode,width:CGFloat,height:CGFloat)->some View {
        let active = selection==node.id
        return Button {selection = active ? nil : node.id} label: {
            VStack(spacing:5) {
                Text(node.title).font(.caption.weight(.semibold)).multilineTextAlignment(.center).lineLimit(2)
                StageLabel(title:node.recovery == nil ? node.displayStatus : "On hold",tone:node.recovery == nil ? color(node.status):.orange)
                    .lineLimit(1).minimumScaleFactor(0.7)
            }.padding(.horizontal,4).frame(width:width,height:height)
                .background(active ? Color.blueAction.opacity(0.09):Color.panel,in:RoundedRectangle(cornerRadius:8))
                .overlay(RoundedRectangle(cornerRadius:8).stroke(active ? Color.linkBlue:Color.quiet.opacity(0.5),lineWidth:active ? 2:1))
                .contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityLabel(node.title+", "+node.role+", "+(node.recovery?.message ?? node.displayStatus))
            .accessibilityAddTraits(active ? .isSelected:[])
    }
    var body: some View {
        let layout=WorkflowLayers(nodes)
        let height:CGFloat=size.isAccessibilitySize ? 158:76
        let step=height+32
        let totalHeight=CGFloat(layout.widths.count)*step
        return GeometryReader { geo in
            let count=CGFloat(max(1,layout.widths.max() ?? 1))
            let available=max(geo.size.width, count*(size.isAccessibilitySize ? 240:142)+10)
            let width=min(208,(available-10)/count-7)
            let points=layout.positions.mapValues { pos in
                CGPoint(x:(CGFloat(pos.column)+0.5)*available/CGFloat(layout.widths[pos.row]),y:(CGFloat(pos.row)+0.5)*step)
            }
            ScrollView([.horizontal,.vertical]) {
                ZStack(alignment:.topLeading) {
                    Canvas { context,canvas in
                        for x in stride(from:6.0,to:canvas.width,by:13) {
                            for y in stride(from:6.0,to:canvas.height,by:13) {
                                context.fill(Path(ellipseIn:CGRect(x:x,y:y,width:1.45,height:1.45)),with:.color(.edge))
                            }
                        }
                        for node in nodes {
                            guard let end=points[node.id] else {continue}
                            for dep in node.deps {
                                guard let start=points[dep],start.y<end.y else {continue}
                                let a=CGPoint(x:start.x,y:start.y+height/2)
                                let b=CGPoint(x:end.x,y:end.y-height/2)
                                var line=Path()
                                line.move(to:a)
                                let mid=(a.y+b.y)/2
                                line.addCurve(to:b,control1:CGPoint(x:a.x,y:mid),control2:CGPoint(x:b.x,y:mid))
                                let active=selection==node.id || selection==dep
                                context.stroke(line,with:.color(active ? .linkBlue:.quiet),lineWidth:active ? 2:1)
                            }
                        }
                    }.allowsHitTesting(false).accessibilityHidden(true)
                    ForEach(nodes) { node in
                        nodeButton(node,width:width,height:height).position(points[node.id] ?? .zero)
                    }
                }.frame(width:available,height:totalHeight)
            }.background(Color.chrome).clipShape(RoundedRectangle(cornerRadius:8))
        }.frame(height:min(totalHeight,480))
    }
}

private struct LiveEventRow:View {
    let item:LiveMessage
    let timeline:Bool
    let showChanges:()->Void
    @State private var expanded=UserDefaults.standard.bool(forKey:PhoneView.expanded)
    var body:some View {
        if item.kind=="phone-message" && !timeline {
            HStack {
                Spacer(minLength:30)
                Text(item.text.isEmpty ? item.title:item.text).textSelection(.enabled).padding(13)
                    .background(Color.panel,in:RoundedRectangle(cornerRadius:16))
            }.padding(.vertical,4).accessibilityLabel("You, "+item.text)
        } else if item.kind=="file-change" {
            Button(action:showChanges) {
                HStack {Label(item.title,systemImage:"doc.text");Spacer();Image(systemName:"chevron.right")}
                    .frame(minHeight:44)
            }.buttonStyle(.plain)
        } else {
            VStack(alignment:.leading,spacing:8){
                HStack(spacing:10){
                    Image(systemName:item.kind=="tool-call" ? "wrench":"point.3.connected.trianglepath.dotted")
                    Text(item.kind=="phone-message" ? "You":ToolListing.name(item.role)).font(.headline)
                    Text(Date(timeIntervalSince1970:Double(item.stamp)/1000),style:.time).font(.footnote).foregroundStyle(Color.quiet)
                }
                if timeline {Text(item.title).font(.callout)}
                else if ["tool-call","error","state"].contains(item.kind) && !item.text.isEmpty && item.text != item.title {
                    DisclosureGroup(item.title,isExpanded:$expanded){Text(item.text).font(.callout.monospaced()).textSelection(.enabled)}
                }else{
                    Text(item.text.isEmpty ? item.title:item.text).textSelection(.enabled)
                }
            }.padding(.vertical,6)
        }
    }
}

struct TaskMessageComposer:View {
    let feed:String
    let run:DesktopActivity.Run
    let node:LiveNode
    var context:String=""
    @EnvironmentObject private var studio:Studio
    @State private var text=""
    @State private var file:Entry?
    @State private var picking=false
    @State private var sending=false
    @State private var ticket=UUID()
    @State private var receipt:DesktopDevice.Receipt?
    @State private var problem:String?
    @State private var pinnedRevision:String?
    @State private var pinnedSession:String?
    @State private var filter=""
    private var device:DesktopDevice? {studio.devices.first{$0.feed==feed}}
    private var current:DesktopDevice.Receipt? {receipt.map{device?.confirmed($0) ?? $0}}
    private var prompt:String {
        var result=text.trimmingCharacters(in:.whitespacesAndNewlines)
        if !context.isEmpty {result+="\n\n"+context}
        if let file,let hash=file.blob?.h,let path=try? JSONEncoder().encode(file.path) {
            result+="\n\nReferenced project file "+String(decoding:path,as:UTF8.self)+" (SHA-256 "+hash+"). Inspect only if this revision is available."
        }
        return result
    }
    private var updated:Bool {
        pinnedRevision != nil && (pinnedRevision != run.controlRevision || pinnedSession != device?.session)
    }
    private var valid:Bool {
        device?.messageVersion==1 && device?.ready==true && run.controlRevision != nil &&
        run.gate=="approved" && run.manualPause != true && !updated &&
        run.tasks.contains{$0.id==node.id && $0.status=="running" && $0.manualPause != true} &&
        (file==nil || studio.space?.visible.contains(where:{$0==file})==true)
    }
    private func changed() {
        if text.isEmpty && file==nil {
            pinnedRevision=nil;pinnedSession=nil
        } else if pinnedRevision==nil {
            pinnedRevision=run.controlRevision;pinnedSession=device?.session
        }
        if current?.state != "queued" && (!text.isEmpty || file != nil) {receipt=nil}
        ticket=UUID();problem=nil
    }
    var body:some View {
        VStack(alignment:.leading,spacing:6) {
            if let problem {Text(problem).foregroundStyle(Color.caution).font(.footnote)}
            if let current {Text(current.message).font(.footnote).foregroundStyle(current.state=="started" ? Color.signal:.quiet)}
            if updated {
                Button("Task changed · Review latest version") {pinnedRevision=run.controlRevision;pinnedSession=device?.session;ticket=UUID()}
            }
            if device?.messageVersion != 1 {
                Label(device?.online==true ? "Update the Mac and relay to message this task.":"Reconnect the owning Mac to message this task.",systemImage:"desktopcomputer").font(.footnote).foregroundStyle(Color.quiet)
            } else {
                if let file {
                    Button {self.file=nil;changed()} label:{Label(file.path,systemImage:"xmark.circle.fill").lineLimit(2)}.frame(minHeight:44)
                    if studio.space?.visible.contains(file) != true {Text("The attached file changed. Remove it and choose its latest version.").font(.footnote)}
                }
                HStack(spacing:6) {
                    Button {picking=true}label:{Image(systemName:"paperclip").font(.title3).frame(width:44,height:44)}.accessibilityLabel("Reference a project file")
                    Divider().frame(height:24)
                    TextField("Message "+ToolListing.name(node.role),text:$text,axis:.vertical).lineLimit(1...5)
                        .onChange(of:text){_,_ in changed()}
                    Button {Task{await send()}} label:{
                        Image(systemName:"arrow.up.circle.fill").font(.system(size:32)).frame(width:44,height:44)
                    }.accessibilityLabel("Send to "+node.title)
                        .disabled(!valid || current?.state=="queued" || text.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty || prompt.utf8.count>4000)
                }.padding(.horizontal,4).padding(.vertical,3).overlay(RoundedRectangle(cornerRadius:12).stroke(Color.quiet))
                if prompt.utf8.count>4000 {Text("Shorten the message and references to 4,000 bytes.").font(.footnote).foregroundStyle(Color.caution)}
                else if !valid && !updated {Text("Waiting for a current, running task on the Mac.").font(.footnote).foregroundStyle(Color.quiet)}
            }
        }.disabled(sending).padding(.horizontal,16).padding(.vertical,8).background(Color.chrome)
            .sheet(isPresented:$picking){
                NavigationStack {
                    List((studio.space?.visible ?? []).filter{filter.isEmpty || $0.path.localizedCaseInsensitiveContains(filter)}){entry in
                        Button(entry.path){file=entry;changed();picking=false}
                    }.searchable(text:$filter).navigationTitle("Reference a file")
                        .toolbar{Button("Cancel"){picking=false}}
                }
            }
    }
    private func send() async {
        guard !sending,valid,current?.state != "queued",!text.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty,let device,let base=studio.space else{return}
        let intended=run,body=prompt,token=ticket
        sending=true;defer{sending=false}
        do {
            let api=try await studio.client()
            guard studio.space?.scope==base.scope,studio.space?.head==base.head,
                let latest=studio.devices.first(where:{$0.feed==feed && $0.session==device.session}),
                studio.verifiedReviews?.desktop.first(where:{$0.feed==feed})?.items.first(where:{$0.id==intended.id})?.controlRevision==intended.controlRevision else {throw Issue.stale}
            let answer=try await api.messageTask(id:token,text:body,task:node.id,run:intended,device:latest,in:base)
            receipt=answer
            if ["queued","started"].contains(answer.state) {text="";file=nil;pinnedRevision=nil;ticket=UUID()}
            await studio.pollDesktops()
        } catch Issue.stale {problem="The task or file changed. Refresh before sending."}
          catch {problem="Delivery unconfirmed. Check Activity or retry this unchanged message to check the same ticket."}
    }
}
#endif
